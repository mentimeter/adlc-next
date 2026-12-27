//! Decisions before a test command starts when a command timed out on this tree earlier in
//! the run, or when its recorded time does not fit the time left in the step budget
//! (contract §6, "A test command that timed out on this tree").
use crate::{PackError, command::running, steps::TIMED_OUT_CAUSE};
use std::{path::Path, time::Duration};

/// The refusal when `command` timed out on this tree earlier in this run and must not start
/// again on the same tree with the same or a smaller budget.
pub(crate) fn timeout_error(
    command: &str,
    ms: u64,
    budget_ms: u64,
    available_ms: u64,
) -> PackError {
    let _ = available_ms;
    PackError::new(
        format!(
            "The test command `{command}` ran for {} s on this tree in this run, and ADLC stopped it at the step time limit ({} s). ADLC did not start it again on the same tree with the same command and budget.",
            ms as f64 / 1000.0,
            budget_ms as f64 / 1000.0
        ),
        "Do not change code for this: no test failed. To run the test command again, commit a change, use a larger test.budgetSeconds, or lower the load or narrow the command. Then call done.",
    )
    .with_cause(TIMED_OUT_CAUSE)
}

/// The refusal when the recorded time of `command` in this run is longer than the budget
/// left in the step.
pub(crate) fn fit_error(command: &str, ms: u64, remaining_ms: u64) -> PackError {
    PackError::new(
        format!(
            "The test command `{command}` took {} s the last time it ran in this run, and only {} s of the step budget was left. ADLC did not start it.",
            ms as f64 / 1000.0,
            remaining_ms as f64 / 1000.0
        ),
        "Do not change code for this: no test failed. To run the test command again, commit a change, use a larger test.budgetSeconds, or lower the load or narrow the command. Then call done.",
    )
    .with_cause(TIMED_OUT_CAUSE)
}

/// When `command` has a recorded time in this run that is longer than `remaining`, the
/// refusal that stops it. The first run of a command has no record and starts.
pub(crate) fn fit_check(run_dir: &Path, command: &str, remaining: Duration) -> Option<PackError> {
    let remaining_ms = u64::try_from(remaining.as_millis()).unwrap_or(u64::MAX);
    let (ms, _) = running::earlier(run_dir, command)?;
    (ms > remaining_ms).then(|| fit_error(command, ms, remaining_ms))
}

/// Checks a command against the ledger's timeout entry and the recorded-time fit check.
pub(crate) fn before_command(
    ctx: &crate::steps::Ctx,
    settled: &crate::test_overlap::Settled,
    command: &str,
    remaining: Duration,
) -> Option<PackError> {
    let error = if let Some(timeout) = settled.timed_out(command) {
        Some(timeout_error(
            command,
            timeout.ms,
            timeout.budget_ms,
            timeout.available_ms,
        ))
    } else {
        fit_check(ctx.run_dir, command, remaining)
    };
    let Some(error) = error else {
        // The command starts. A long one waits first while the machine is loaded.
        crate::load_wait::before(ctx.run_dir, command);
        return None;
    };
    if let Some(cause) = error.cause {
        crate::trace::cause(cause);
    }
    Some(error)
}
