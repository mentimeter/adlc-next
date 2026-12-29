//! A review fix that still fails its checks after the last try: ADLC reverts it, and the
//! run goes on with no owner question (contract §6, "Review: a fix that fails its checks").
use crate::git::Repo;
use crate::refusal::Refusal;
use crate::state::{self, RunState};
use crate::steps::StepTable;
use adlc_review::revert::{At, Check, Revert};
use adlc_review::step::Kind;

/// The steps after a review step that prove its fix. The run reaches them in this order.
const PROOF: &[&str] = &[
    "build",
    "static-checks",
    "removal-check",
    "advisory-check",
    "mutation",
];

/// The outcome of the last try at `step`.
pub(crate) struct Reverted {
    /// The review step whose fix ADLC reverted, or tried to revert.
    pub(crate) review: &'static str,
    pub(crate) check: Check,
    pub(crate) revert: Revert,
}

/// The check that the last done at a proof step failed, from the causes that the checks noted.
fn failed_check() -> Option<Check> {
    use adlc_packs::trace::noted;
    if noted("mutants-survived") {
        Some(Check::Mutation)
    } else if noted("static-check-failed") || noted("lint-failed") {
        Some(Check::StaticChecks)
    } else if noted("test-failed") {
        Some(Check::TestCommand)
    } else {
        None
    }
}

/// The review step whose fix the step at `open` proves: the review step just before it, with
/// only proof steps between them.
fn proved_review(steps: &[String], open: usize) -> Option<&'static str> {
    if !matches!(
        steps.get(open).map(String::as_str),
        Some("build" | "static-checks" | "mutation")
    ) {
        return None;
    }
    let before = steps.get(..open)?;
    let review = before
        .iter()
        .rev()
        .find(|id| !PROOF.contains(&id.as_str()))?;
    match review.as_str() {
        "review" => Some("review"),
        "second-opinion" => Some("second-opinion"),
        _ => None,
    }
}

/// Revert the review fix that the refusal at `step` belongs to, when this refusal is its last
/// try. `None` leaves the refusal to the usual count and handover.
/// Whether a refused `done` at `step` checks a review fix, so its last try reverts that fix
/// instead of handing over (contract §6, "Review: a fix that fails its checks").
pub(crate) fn checks_a_review_fix(
    repo: &Repo,
    st: &RunState,
    table: &StepTable,
    step: &str,
) -> bool {
    if crate::second_opinion_step::review_like(step) {
        return true;
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    crate::signals::ids(&dir, table).is_ok_and(|steps| {
        steps.get(st.open).map(String::as_str) == Some(step)
            && proved_review(&steps, st.open).is_some()
    })
}

pub(crate) fn on_last_try(
    repo: &Repo,
    st: &RunState,
    table: &StepTable,
    step: &str,
    message: &str,
) -> Option<Reverted> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let (review, check, at) = if crate::second_opinion_step::review_like(step) {
        let review = if step == "review" {
            "review"
        } else {
            "second-opinion"
        };
        (review, Check::TestCommand, At::Rerun { message })
    } else {
        let steps = crate::signals::ids(&dir, table).ok()?;
        if steps.get(st.open).map(String::as_str) != Some(step) {
            return None;
        }
        (proved_review(&steps, st.open)?, failed_check()?, At::Proof)
    };
    let revert = match adlc_review::revert::revert(
        &repo.top,
        &dir,
        &st.run,
        st.folder(),
        Kind::for_step(review),
        step,
        check,
        at,
    ) {
        Ok(revert) => revert?,
        Err(error) => Revert::Blocked {
            reason: error,
            action: "Restore the files that the review fix changed to the reviewed tree, commit them, then call done.".into(),
        },
    };
    if let Revert::Restored { ids, paths, .. } = &revert {
        log_reverted(&dir, review, step, check.id(), ids, paths);
    }
    Some(Reverted {
        review,
        check,
        revert,
    })
}

fn log_reverted(
    dir: &std::path::Path,
    review: &str,
    step: &str,
    check: &str,
    ids: &[String],
    paths: &[String],
) {
    let _ = state::append_log(
        dir,
        &serde_json::json!({
            "event": "review-fix-reverted", "ts": crate::engine::now_millis(),
            "step": review, "at": step, "check": check, "ids": ids, "paths": paths,
        }),
    );
}

/// What a pending revert did during `done`.
pub(crate) enum DonePending {
    Completed,
    Blocked {
        review: &'static str,
        step: String,
        check: Check,
        reason: String,
        action: String,
    },
}

/// Complete a pending revert of either review step, if there is one. While the owner handover
/// is open (`waiting_for` is the owner), ADLC only looks for the owner's commit. An error
/// returns a refusal that stops `done` and names the owner's next action.
pub(crate) fn complete_pending_on_done(
    repo: &Repo,
    st: &mut crate::state::RunState,
) -> Result<Option<DonePending>, Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let allow_work = st.waiting_for != crate::state::WaitingFor::Owner;
    for kind in [Kind::Review, Kind::SecondOpinion] {
        let outcome = match adlc_review::revert::complete_pending(
            &repo.top,
            &dir,
            &st.run,
            st.folder(),
            kind,
            allow_work,
        ) {
            Ok(Some(outcome)) => outcome,
            Ok(None) => continue,
            Err(error) => {
                return Err(Refusal::new(
                    "not-ready",
                    format!(
                        "The fix of step `{}` failed its checks, and ADLC could not complete its revert: {error}",
                        kind.id()
                    ),
                    "Ask the owner to inspect the run state and working tree, fix the cause, then call done. The fix that failed stays in the tree until the revert completes.",
                ));
            }
        };
        match outcome {
            adlc_review::revert::PendingOutcome::Completed {
                review,
                step,
                check,
                ids,
                paths,
                ..
            } => {
                let review_static = static_review(&review);
                log_reverted(&dir, review_static, &step, &check, &ids, &paths);
                let question = format!("{}{step}", crate::engine::HANDOVER_PREFIX);
                if st.questions.iter().any(|q| q.id == question) {
                    st.questions.retain(|q| q.id != question);
                }
                if st.questions.is_empty() {
                    st.waiting_for = crate::state::WaitingFor::Agent;
                }
                st.flail.remove(&step);
                st.nudges.remove(&step);
                st.waits.remove(&step);
                st.plan_problems.remove(&step);
                st.tried.remove(&step);
                st.rerun_failures.remove(&step);
                if st
                    .counted_refusal
                    .as_ref()
                    .is_some_and(|refusal| refusal.step == step)
                {
                    st.counted_refusal = None;
                }
                return Ok(Some(DonePending::Completed));
            }
            adlc_review::revert::PendingOutcome::Blocked {
                review,
                step,
                check,
                reason,
                action,
            } => {
                return Ok(Some(DonePending::Blocked {
                    review: static_review(&review),
                    step,
                    check: Check::from_id(&check).unwrap_or(Check::TestCommand),
                    reason,
                    action,
                }));
            }
        }
    }
    Ok(None)
}

fn static_review(review: &str) -> &'static str {
    if review == "second-opinion" {
        "second-opinion"
    } else {
        "review"
    }
}

#[cfg(test)]
mod tests {
    use super::proved_review;

    #[test]
    fn a_proof_step_belongs_to_the_review_step_just_before_it() {
        let steps = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        for (name, ids, open, expected) in [
            (
                "build after review",
                steps(&["build", "mutation", "review", "build"]),
                3,
                Some("review"),
            ),
            (
                "mutation after review",
                steps(&["review", "build", "static-checks", "mutation"]),
                3,
                Some("review"),
            ),
            (
                "build after second opinion",
                steps(&["review", "second-opinion", "build"]),
                2,
                Some("second-opinion"),
            ),
            ("first build", steps(&["plan", "build"]), 1, None),
            (
                "build after the pull request",
                steps(&["review", "pull-request", "build"]),
                2,
                None,
            ),
            (
                "not a proof step",
                steps(&["review", "advisory-check"]),
                1,
                None,
            ),
            ("review itself", steps(&["build", "review"]), 1, None),
        ] {
            assert_eq!(proved_review(&ids, open), expected, "{name}");
        }
    }
}
