//! Thin workflow adapters: the pack crate owns every build check.
use crate::steps::{CheckCtx, Dispatch, Outcome, Step, StepTable};
use adlc_packs::steps::{self, Ctx, Verdict};

const TEST_BRIEF: &str = "Write the failing test for run {run}. Read .adlc/changes/{run}/ticket.json and spec.md. Write only files matching the pack's testFiles globs. Commit the change, then call done; the core runs the repository's test.command and requires a nonzero exit code. The core then freezes the changed test files and the test-command config. Do not change the implementation in this step.";
const BUILD_BRIEF: &str = "Build the approved change for run {run}. Read .adlc/changes/{run}/ticket.json and spec.md. Keep the frozen tests and .adlc/config.json unchanged. Change the implementation so the test command and every Check N in the Appendix pass. Commit the change, then call done; the core runs every check itself.";

pub fn table() -> StepTable {
    StepTable::new(vec![
        Step { id: "test-first", instruction: "Dispatch the builder to write a failing test for the approved plan. Commit the change, then call done; the core runs test.command and freezes the test files. A skip needs tests.skipReason in the ticket.", may_write: steps::may_write_test_first(), why: "The test must fail for the missing behaviour before the implementation changes.", check: test_first, dispatch: Some(test_builder) },
        Step { id: "build", instruction: "Dispatch the builder to change the implementation, not the frozen tests or test-command config. Commit the change, then call done; the core runs test.command and every Appendix check itself.", may_write: &["**"], why: "The core verifies the approved outcomes instead of trusting an agent's report.", check: build, dispatch: Some(builder) },
        Step { id: "static-checks", instruction: "Call done to run the applicable language packs' static checks. If a check fails, dispatch the builder to fix it without changing frozen tests. Commit the change, then call done again.", may_write: &["**"], why: "Every changed language gets its pack's static checks.", check: static_checks, dispatch: None },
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
    check_core_test_setting(ctx, steps::test_first)
}
fn build(ctx: &CheckCtx) -> Outcome {
    check_core_test_setting(ctx, steps::build)
}
fn static_checks(ctx: &CheckCtx) -> Outcome {
    if ctx.on_done {
        let state = match crate::signals::load(ctx.state_dir) {
            Ok(state) => state,
            Err(refusal) => {
                return Outcome::NotReady {
                    message: refusal.message,
                    next: refusal.next,
                };
            }
        };
        // Escalated runs must retain their real test-first/build freezes.
        let minimal = state.is_some_and(|state| {
            state.derived.steps.iter().any(|step| step == "minimal")
                && !state.derived.steps.iter().any(|step| step == "build")
        });
        if minimal {
            match steps::built_snapshot_moved(&pack_context(ctx)) {
                Ok(true) => match crate::signals::minimal(ctx) {
                    Outcome::Pass => {}
                    other => return other,
                },
                Ok(false) => {}
                Err(error) => {
                    return Outcome::NotReady {
                        message: error.message,
                        next: error.next,
                    };
                }
            }
        }
    }
    check(ctx, steps::static_checks)
}
pub fn record_minimal(ctx: &CheckCtx) -> Outcome {
    check(ctx, steps::record_minimal)
}
pub fn prepare_without_test_first(ctx: &CheckCtx) -> Outcome {
    check_core_test_setting(ctx, steps::prepare_without_test_first)
}
fn check_core_test_setting(ctx: &CheckCtx, run: fn(&Ctx) -> Verdict) -> Outcome {
    if ctx.on_done {
        let signals = match crate::signals::load(ctx.state_dir) {
            Ok(signals) => signals,
            Err(refusal) => {
                return Outcome::NotReady {
                    message: refusal.message,
                    next: refusal.next,
                };
            }
        };
        if signals.is_some_and(|state| {
            state
                .signals
                .contains(adlc_signals::SignalId::BehaviorChange)
        }) {
            let path = ctx
                .top
                .join(format!(".adlc/changes/{}/ticket.json", ctx.run));
            let ticket: Option<serde_json::Value> = std::fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice(&bytes).ok());
            if ticket
                .as_ref()
                .is_none_or(|ticket| ticket["tests"]["required"] != true)
            {
                return Outcome::NotReady {
                    message: "tests.required is set by the core for a behavior-change run.".into(),
                    next:
                        "Restore tests.required to true and write a failing test, then call done."
                            .into(),
                };
            }
        }
    }
    check(ctx, run)
}
fn check(ctx: &CheckCtx, run: fn(&Ctx) -> Verdict) -> Outcome {
    if !ctx.on_done {
        return Outcome::NotReady {
            message: "The core runs this check on done.".into(),
            next: "Commit the change, then call done.".into(),
        };
    }
    match run(&pack_context(ctx)) {
        Verdict::Pass => Outcome::Pass,
        Verdict::NotReady { message, next } => Outcome::NotReady { message, next },
    }
}
fn pack_context<'a>(ctx: &CheckCtx<'a>) -> Ctx<'a> {
    Ctx {
        top: ctx.top,
        run: ctx.run,
        run_dir: ctx.state_dir,
        deadline: std::time::Instant::now() + steps::STEP_BUDGET,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prepare_without_test_first_cannot_override_a_behavior_signal() {
        let top = crate::testutil::temp_repo("signals-prepare-required");
        let dir = top.join("run-state");
        std::fs::create_dir_all(&dir).unwrap();
        let run = "T-0000000000000000000000000A";
        std::fs::write(dir.join("signals.json"), json!({
            "base":null,"signals":[{"id":"behavior-change","from":"request","reason":"changes behavior"}],
            "steps":["plan","test-first","build"],"notRun":[],"reviewers":[],"size":"standard"
        }).to_string()).unwrap();
        let changes = top.join(format!(".adlc/changes/{run}"));
        std::fs::create_dir_all(&changes).unwrap();
        let mut ticket: serde_json::Value = serde_json::from_str(include_str!(
            "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(run);
        ticket["tests"] = json!({"required":false,"skipReason":"trust me"});
        let edited = ticket.to_string();
        std::fs::write(changes.join("ticket.json"), &edited).unwrap();
        let ctx = CheckCtx {
            top: &top,
            run,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        };
        let outcome = prepare_without_test_first(&ctx);
        assert!(
            matches!(outcome, Outcome::NotReady {ref message, ..} if message.contains("This run requires a failing test before build")),
            "{outcome:?}"
        );
        assert_eq!(
            std::fs::read_to_string(changes.join("ticket.json")).unwrap(),
            edited
        );
        assert!(!dir.join("frozen.json").exists());
    }
}
