//! Thin workflow adapters: the pack crate owns every build check.
use crate::steps::{CheckCtx, Dispatch, Outcome, Step, StepTable};
use adlc_packs::steps::{self, Ctx, Verdict};

const TEST_BRIEF: &str = "Write the failing test for run {run}. Read .adlc/changes/{run}/ticket.json and spec.md. Write only files matching the pack's testFiles globs. Call done when the test is on disk; the core runs the repository's test.command and requires a nonzero exit code. The core then freezes the changed test files and the test-command config. Do not change the implementation in this step.";
const BUILD_BRIEF: &str = "Build the approved change for run {run}. Read .adlc/changes/{run}/ticket.json and spec.md. Keep the frozen tests and .adlc/config.json unchanged. Change the implementation so the test command and every Check N in the Appendix pass. Call done when the code is on disk; the core runs every check itself.";

pub fn table() -> StepTable {
    StepTable::new(vec![
        Step { id: "test-first", instruction: "Dispatch the builder to write a failing test for the approved plan. Call done when it is on disk; the core runs test.command and freezes the test files. A skip needs tests.skipReason in the ticket.", may_write: steps::may_write_test_first(), why: "The test must fail for the missing behaviour before the implementation changes.", check: test_first, dispatch: Some(test_builder) },
        Step { id: "build", instruction: "Dispatch the builder to change the implementation, not the frozen tests or test-command config. Call done when the code is on disk; the core runs test.command and every Appendix check itself.", may_write: &["**"], why: "The core verifies the approved outcomes instead of trusting an agent's report.", check: build, dispatch: Some(builder) },
        Step { id: "static-checks", instruction: "Call done to run the applicable language packs' static checks. If a check fails, dispatch the builder to fix it without changing frozen tests, then call done again.", may_write: &["**"], why: "Every changed language gets its pack's static checks.", check: static_checks, dispatch: None },
    ]).expect("build steps have unique ids and short instructions")
}
fn test_builder(_: &CheckCtx) -> Option<Dispatch> {
    dispatch(TEST_BRIEF)
}
fn builder(_: &CheckCtx) -> Option<Dispatch> {
    dispatch(BUILD_BRIEF)
}
fn dispatch(brief: &'static str) -> Option<Dispatch> {
    Some(Dispatch {
        role: "builder",
        model: None,
        effort: None,
        brief,
        input: None,
    })
}
fn test_first(ctx: &CheckCtx) -> Outcome {
    check(ctx, steps::test_first)
}
fn build(ctx: &CheckCtx) -> Outcome {
    check(ctx, steps::build)
}
fn static_checks(ctx: &CheckCtx) -> Outcome {
    check(ctx, steps::static_checks)
}
pub fn record_minimal(ctx: &CheckCtx) -> Outcome {
    check(ctx, steps::record_minimal)
}
pub fn prepare_without_test_first(ctx: &CheckCtx) -> Outcome {
    check(ctx, steps::prepare_without_test_first)
}
fn check(ctx: &CheckCtx, run: fn(&Ctx) -> Verdict) -> Outcome {
    if !ctx.on_done {
        return Outcome::NotReady {
            message: "The core runs this check on done.".into(),
            next: "Call done when the work is on disk.".into(),
        };
    }
    match run(&Ctx {
        top: ctx.top,
        run: ctx.run,
        run_dir: ctx.state_dir,
        deadline: std::time::Instant::now() + steps::STEP_BUDGET,
    }) {
        Verdict::Pass => Outcome::Pass,
        Verdict::NotReady { message, next } => Outcome::NotReady { message, next },
    }
}
