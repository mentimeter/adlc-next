//! The one line that the main agent tells the owner when the run enters a new phase (contract
//! §7.2, "Packet field: `phaseIntro`"). The lines are fixed text, so every run explains a phase
//! the same way.
use std::path::Path;

/// Why the run went back to a phase it had passed. Only P4 Build has more than one line for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Return {
    /// Review findings, a feedback round or a new signal sent the run back.
    Findings,
    /// A merge with the default branch wrote new lines, so its resolution round rebuilds.
    MergeResolution,
}

/// The line for a move from the phase `previous` (`None` at the first step of a run) to the
/// phase `current`, or `None` when the phase did not change.
pub(crate) fn line(previous: Option<u8>, current: u8, why: Return) -> Option<&'static str> {
    if previous == Some(current) {
        return None;
    }
    let back = previous.is_some_and(|previous| previous > current);
    Some(match (current, back, why) {
        (1, false, _) => "**P1 Plan:** writing the plan and how we'll know it's done.",
        (1, true, _) => "**P1 Plan again:** a new signal needs your approval of the plan.",
        (3, _, _) => "**P3 Test:** writing the tests that will prove the change, failing for now.",
        (4, false, _) => "**P4 Build:** implementing the plan, then running automated checks.",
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

/// The line for the step at `open` of the run in `dir`, from the phases of that step and the
/// step before it in the run's schedule.
pub(crate) fn for_step(dir: &Path, open: usize) -> Option<&'static str> {
    let steps = crate::state::step_ids(dir)?;
    let current = adlc_signals::steps::phase(steps.get(open)?)?;
    let previous = match open.checked_sub(1) {
        None => None,
        Some(index) => Some(adlc_signals::steps::phase(steps.get(index)?)?),
    };
    let why = if crate::reopen::resolution_at(dir, open) {
        Return::MergeResolution
    } else {
        Return::Findings
    };
    line(previous, current, why)
}

#[cfg(test)]
mod tests {
    use super::{Return, line};

    #[test]
    fn each_phase_move_has_its_line() {
        use Return::{Findings, MergeResolution};
        let rows: &[(Option<u8>, u8, Return, Option<&str>)] = &[
            (
                None,
                1,
                Findings,
                Some("**P1 Plan:** writing the plan and how we'll know it's done."),
            ),
            (
                None,
                4,
                Findings,
                Some("**P4 Build:** implementing the plan, then running automated checks."),
            ),
            (Some(1), 1, Findings, None),
            (Some(4), 4, Findings, None),
            (Some(5), 5, Findings, None),
            (
                Some(1),
                3,
                Findings,
                Some("**P3 Test:** writing the tests that will prove the change, failing for now."),
            ),
            (
                Some(1),
                4,
                Findings,
                Some("**P4 Build:** implementing the plan, then running automated checks."),
            ),
            (
                Some(3),
                4,
                Findings,
                Some("**P4 Build:** implementing the plan, then running automated checks."),
            ),
            (
                Some(4),
                5,
                Findings,
                Some("**P5 Review:** reviewers check the diff before the pull request."),
            ),
            (
                Some(5),
                4,
                Findings,
                Some("**P4 Build again:** fixing the flagged findings, then re-checking."),
            ),
            (
                Some(5),
                4,
                MergeResolution,
                Some("**P4 Build again:** re-checking the merge resolution."),
            ),
            (
                Some(4),
                1,
                Findings,
                Some("**P1 Plan again:** a new signal needs your approval of the plan."),
            ),
            (
                Some(5),
                1,
                Findings,
                Some("**P1 Plan again:** a new signal needs your approval of the plan."),
            ),
            (Some(1), 2, Findings, None),
        ];
        for (previous, current, why, want) in rows {
            assert_eq!(
                line(*previous, *current, *why),
                *want,
                "move from {previous:?} to {current} ({why:?})"
            );
        }
    }
}
