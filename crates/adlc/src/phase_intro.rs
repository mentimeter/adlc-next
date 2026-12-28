//! The one line that the main agent tells the owner when the run enters a new phase (contract
//! §7.2, "Packet field: `phaseIntro`"). The lines are fixed text, so every run explains a phase
//! the same way.
use crate::state::RunState;
use serde_json::Value;
use std::path::Path;

/// Why the run went back to a phase it had passed. P4 Build has a line for each reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Return {
    /// Review findings, a feedback round or a new signal sent the run back.
    Findings,
    /// A merge with the default branch wrote new lines, so its resolution round rebuilds.
    MergeResolution,
}

/// The line for a move from `previous` (`None` at the first step) to `current` at `step`,
/// or `None` when the phase did not change. `planned` says whether the run's schedule has a
/// `plan` step: a run without one has no plan to implement.
pub(crate) fn line(
    previous: Option<u8>,
    current: u8,
    step: &str,
    why: Return,
    planned: bool,
) -> Option<&'static str> {
    if previous == Some(current) {
        return None;
    }
    let back = previous.is_some_and(|previous| previous > current);
    Some(match (current, back, why) {
        (1, false, _) => "**P1 Plan:** writing the plan and how we'll know it's done.",
        (1, true, _) if step == "plan-approval" => {
            "**P1 Plan again:** a new signal needs your approval of the plan."
        }
        (1, true, _) => "**P1 Plan again:** checking the plan after a new signal.",
        (3, _, _) => "**P3 Test:** writing the tests that will prove the change, failing for now.",
        (4, false, _) if planned => {
            "**P4 Build:** implementing the plan, then running automated checks."
        }
        (4, false, _) => "**P4 Build:** making the change, then running automated checks.",
        (4, true, Return::Findings) => {
            "**P4 Build again:** fixing the flagged findings, then re-checking."
        }
        (4, true, Return::MergeResolution) => {
            "**P4 Build again:** re-checking the merge resolution."
        }
        (5, _, _) => "**P5 Review:** reviewers check the diff before the pull request.",
        _ => return None,
    })
}

/// The line for the step at `open` of the run in `dir`, from the recorded phase of the last
/// intro that the main agent got, or the phase of the step before it in the run's schedule
/// when the run has no record.
pub(crate) fn for_step(
    dir: &Path,
    open: usize,
    recorded: Option<u8>,
    tests_first: bool,
) -> Option<&'static str> {
    let steps = crate::state::step_ids(dir)?;
    let step = steps.get(open)?;
    let current = adlc_signals::steps::phase(step)?;
    let previous = match recorded {
        Some(phase) => Some(phase),
        None => match open.checked_sub(1) {
            None => None,
            Some(index) => Some(adlc_signals::steps::phase(steps.get(index)?)?),
        },
    };
    let why = if crate::reopen::resolution_at(dir, open) {
        Return::MergeResolution
    } else {
        Return::Findings
    };
    let line = line(
        previous,
        current,
        step,
        why,
        steps.iter().any(|step| step == "plan"),
    )?;
    // With test-first off, P3 writes no test (contract §6, "Test-first: off").
    Some(if step == "test-first" && !tests_first {
        TEST_FIRST_OFF
    } else {
        line
    })
}

/// The P3 line of a run whose test-first mode is off.
pub(crate) const TEST_FIRST_OFF: &str =
    "**P3 Test:** off for this run. The builder writes the tests in P4.";

/// Records the phase of the intro line that `reply` gives the main agent, if it gives one.
pub(crate) fn record(st: &mut RunState, reply: &Value) {
    if reply.get("phaseIntro").and_then(Value::as_str).is_some()
        && let Some(phase) = reply["stepPhase"]["number"]
            .as_u64()
            .and_then(|number| u8::try_from(number).ok())
    {
        st.last_intro_phase = Some(phase);
    }
}

#[cfg(test)]
mod tests {
    use super::{Return, line};

    /// The previous phase, the current phase, the step, why the run returned, whether the
    /// schedule has a `plan` step, and the line.
    type Row<'a> = (Option<u8>, u8, &'a str, Return, bool, Option<&'a str>);

    #[test]
    fn each_phase_move_has_its_line() {
        use Return::{Findings, MergeResolution};
        let rows: &[Row<'_>] = &[
            (
                None,
                1,
                "plan",
                Findings,
                true,
                Some("**P1 Plan:** writing the plan and how we'll know it's done."),
            ),
            (
                None,
                4,
                "build",
                Findings,
                true,
                Some("**P4 Build:** implementing the plan, then running automated checks."),
            ),
            (Some(1), 1, "plan-approval", Findings, true, None),
            (Some(4), 4, "build", Findings, true, None),
            (Some(5), 5, "review", Findings, true, None),
            (
                Some(1),
                3,
                "test-first",
                Findings,
                true,
                Some("**P3 Test:** writing the tests that will prove the change, failing for now."),
            ),
            (
                Some(1),
                4,
                "build",
                Findings,
                true,
                Some("**P4 Build:** implementing the plan, then running automated checks."),
            ),
            (
                Some(3),
                4,
                "build",
                Findings,
                true,
                Some("**P4 Build:** implementing the plan, then running automated checks."),
            ),
            (
                Some(4),
                5,
                "review",
                Findings,
                true,
                Some("**P5 Review:** reviewers check the diff before the pull request."),
            ),
            (
                Some(5),
                4,
                "build",
                Findings,
                true,
                Some("**P4 Build again:** fixing the flagged findings, then re-checking."),
            ),
            (
                Some(5),
                4,
                "build",
                MergeResolution,
                true,
                Some("**P4 Build again:** re-checking the merge resolution."),
            ),
            (
                Some(1),
                4,
                "static-checks",
                Findings,
                true,
                Some("**P4 Build:** implementing the plan, then running automated checks."),
            ),
            (
                Some(3),
                4,
                "mutation",
                Findings,
                true,
                Some("**P4 Build:** implementing the plan, then running automated checks."),
            ),
            (Some(4), 4, "static-checks", Findings, true, None),
            (
                Some(5),
                4,
                "mutation",
                Findings,
                true,
                Some("**P4 Build again:** fixing the flagged findings, then re-checking."),
            ),
            (
                Some(4),
                1,
                "plan-approval",
                Findings,
                true,
                Some("**P1 Plan again:** a new signal needs your approval of the plan."),
            ),
            (
                Some(5),
                1,
                "premortem",
                Findings,
                true,
                Some("**P1 Plan again:** checking the plan after a new signal."),
            ),
            (
                Some(4),
                1,
                "questions",
                Findings,
                true,
                Some("**P1 Plan again:** checking the plan after a new signal."),
            ),
            (Some(1), 2, "unknown", Findings, true, None),
            (
                None,
                4,
                "minimal",
                Findings,
                false,
                Some("**P4 Build:** making the change, then running automated checks."),
            ),
        ];
        for (previous, current, step, why, planned, want) in rows {
            assert_eq!(
                line(*previous, *current, step, *why, *planned),
                *want,
                "move from {previous:?} to {current} at {step} ({why:?})"
            );
        }

        let dir = crate::testutil::temp_dir("phase-intro");
        // The step after `build`, whether test-first is on, and the line.
        for (step, tests_first, expected) in [
            (
                "plan-approval",
                true,
                "**P1 Plan again:** a new signal needs your approval of the plan.",
            ),
            (
                "premortem",
                true,
                "**P1 Plan again:** checking the plan after a new signal.",
            ),
            (
                "test-first",
                true,
                "**P3 Test:** writing the tests that will prove the change, failing for now.",
            ),
            (
                "test-first",
                false,
                "**P3 Test:** off for this run. The builder writes the tests in P4.",
            ),
            (
                "plan-approval",
                false,
                "**P1 Plan again:** a new signal needs your approval of the plan.",
            ),
            (
                "base-proof",
                false,
                "**P3 Test:** writing the tests that will prove the change, failing for now.",
            ),
        ] {
            std::fs::write(
                dir.join("step-table.json"),
                serde_json::json!({"steps": ["build", step]}).to_string(),
            )
            .unwrap();
            assert_eq!(
                super::for_step(&dir, 1, None, tests_first),
                Some(expected),
                "{step} {tests_first}"
            );
        }

        // The recorded phase is the previous phase, also at a later step of the
        // current phase. Without a record, the schedule's previous step still decides.
        let recorded = crate::testutil::temp_dir("phase-intro-recorded");
        std::fs::write(
            recorded.join("step-table.json"),
            serde_json::json!({"steps":["plan","build","static-checks","mutation"]}).to_string(),
        )
        .unwrap();
        let build = "**P4 Build:** implementing the plan, then running automated checks.";
        let again = "**P4 Build again:** fixing the flagged findings, then re-checking.";
        let rows: &[(usize, Option<u8>, Option<&str>)] = &[
            (2, Some(1), Some(build)),
            (3, Some(3), Some(build)),
            (2, Some(4), None),
            (3, Some(5), Some(again)),
            (2, None, None),
        ];
        for (open, previous, want) in rows {
            assert_eq!(
                super::for_step(&recorded, *open, *previous, true),
                *want,
                "recorded {previous:?} at index {open}"
            );
        }
    }
}
