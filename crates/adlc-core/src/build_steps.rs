//! Thin workflow adapters: the pack crate owns every build check.
use crate::steps::{CheckCtx, Dispatch, DispatchInput, Outcome, Step, StepTable};
use adlc_packs::steps::{self, Ctx, Verdict};

macro_rules! test_quality_checks {
    () => {
        "If a test needs an outside tool CI may not install, make it skip when the tool is missing outside CI and fail when it is missing in CI. Make filters reject edge values such as the bare `--`."
    };
}

macro_rules! test_brief {
    (head, $caller:literal, $tail:literal) => {
        test_brief!($caller, "and requires a nonzero exit code.", $tail)
    };
    (start, $caller:literal, $tail:literal) => {
        test_brief!($caller, "on the run's starting tree. The command must pass on that tree alone and fail with the committed tests overlaid.", $tail)
    };
    ($caller:literal, $proof:literal, $tail:literal) => {
        concat!("Write the failing test for run {run}. Read .adlc/changes/{run}/ticket.json and spec.md. Write only files matching the pack's testFiles globs. Format the test files with the pack's formatter before committing; the core runs the packs' format checks on them before freezing. ", test_quality_checks!(), " Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Commit the change, then call done", $caller,
        "; the core runs test.command, or the test.scopes command that covers the whole change, ", $proof,
        " At test-first, it freezes the tests, .adlc/config.json and ticket.json. Do not change the implementation", $tail)
    };
}
macro_rules! joined_test_brief {
    ($tree:ident) => {
        test_brief!($tree, " yourself", " before test-first passes. When the reply says \"Continue as the builder\", follow it in this session through build, static-checks and mutation; do not dispatch. When a refusal says to dispatch the builder, you are the builder: do that work yourself. When the reply says return, or done refuses with waiting-for-…, stop and report in one line.")
    };
}
const TEST_BRIEF: &str = test_brief!(head, "", ".");
const JOINED_TEST_BRIEF: &str = joined_test_brief!(head);
const TEST_BRIEF_AT_START: &str = test_brief!(start, "", ".");
const JOINED_TEST_BRIEF_AT_START: &str = joined_test_brief!(start);
const BUILD_BRIEF: &str = "Build the approved change for run {run}. Read .adlc/changes/{run}/ticket.json and spec.md. Keep the tests, .adlc/config.json and ticket.json unchanged; they were frozen at test-first. Change the implementation so the test command and every Check N in the Appendix pass. Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Commit the change, then call done; the core runs every check itself. After build passes, keep calling done in this session while the reply says \"Continue as the builder\". If a refusal says to dispatch the builder, do that work yourself. When the reply says return, or done refuses with waiting-for-…, stop and report in one line.";
const STATIC_FIX_BRIEF: &str = "Call done to run the applicable language packs' static checks. If a check fails, fix it without changing the frozen tests, .adlc/config.json and ticket.json. Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Commit the change, then call done again. If a refusal says to dispatch the builder, do that work yourself. Keep following \"Continue as the builder\" in this session. When the reply says return, or done refuses with waiting-for-…, stop and report in one line.";
pub(crate) const JOINED_TEST_INSTRUCTION: &str = concat!(
    "Dispatch the builder once to write the failing test for the approved plan. It calls done itself and continues in its own session through build, static-checks and mutation while told \"Continue as the builder\". It must not change the implementation before test-first passes; the tests, .adlc/config.json and ticket.json are then frozen. The builder follows these rules: ",
    test_quality_checks!(),
    " Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Commit the change, then call done. A skip needs tests.skipReason in the ticket. When the builder returns, call next and follow that packet."
);
pub(crate) const HAND_BACK: &str = "Return to the main agent now with a one-line result. Do not dispatch and do not answer questions; the main agent continues the run.";
pub(crate) const BUILDER_RUNNING: &str = "A builder was already dispatched for this step. If it is still running, wait for it to return, then call next. Dispatch again only if it ended without finishing.";

pub(crate) fn test_first_brief(joined: bool, at_start: bool) -> &'static str {
    match (joined, at_start) {
        (false, false) => TEST_BRIEF,
        (false, true) => TEST_BRIEF_AT_START,
        (true, false) => JOINED_TEST_BRIEF,
        (true, true) => JOINED_TEST_BRIEF_AT_START,
    }
}
macro_rules! existing_build_brief {
    () => {
        "Call done. Only change code to make a failing check pass; never change the frozen tests."
    };
}
pub(crate) const EXISTING_BUILD_BRIEF: &str = existing_build_brief!();
pub(crate) const EXISTING_REQUEST_BUILD_BRIEF: &str = concat!(
    existing_build_brief!(),
    " Read .adlc/changes/{run}/spec.md and write the code for the Done-when lines the commits do not do yet, until the test command and every Check N pass. Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Commit the change, then call done."
);
macro_rules! mutation_brief {
    () => {
        "Strengthen tests for run {run}. Keep implementation and frozen tests, .adlc/config.json and ticket.json unchanged. Add tests in new test files to kill surviving mutants, or give a reason for each in .adlc/changes/{run}/mutation.json. Use {\"schema\":\"adlc.mutation-notes/1\",\"explanations\":[{\"mutant\":\"<survivor id>\",\"reason\":\"<why no test can kill it>\"}]} with {mutant, reason} entries. Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Commit the change, then call done to rerun mutation. Survivors or request:\n{request}"
    };
}
const MUTATION_BRIEF: &str = mutation_brief!();
const CONTINUE_MUTATION_BRIEF: &str = concat!(
    "Continue as the builder in this session; do not dispatch. If a refusal says to dispatch the builder, do that work yourself. ",
    mutation_brief!()
);

pub(crate) fn joined(dir: &std::path::Path, table: &StepTable) -> bool {
    table.signal_driven()
        && crate::signals::signal_ids(dir, table).is_ok_and(|ids| ids == ["behavior-change"])
}

pub(crate) fn builder_packet(
    ctx: &CheckCtx,
    step: &str,
    joined: bool,
    builder_step: Option<&str>,
    existing_work: bool,
    test_at_start: bool,
    request: &str,
) -> String {
    let brief = match step {
        "test-first" => test_first_brief(joined, test_at_start),
        "build"
            if joined || matches!(builder_step, Some("build" | "static-checks" | "mutation")) =>
        {
            if existing_work {
                EXISTING_BUILD_BRIEF
            } else {
                BUILD_BRIEF
            }
        }
        "static-checks" => STATIC_FIX_BRIEF,
        "mutation" => {
            let mut dispatch = mutation_builder(ctx).expect("mutation has a builder");
            // Include the prefix in the template so the survivor excerpt's cut
            // still leaves the whole instruction within the packet word limit.
            dispatch.brief = CONTINUE_MUTATION_BRIEF;
            return dispatch.brief_for(ctx.run, request, &ctx.state_dir.join("request.txt"));
        }
        _ => return HAND_BACK.into(),
    };
    let brief = dispatch(brief).expect("builder brief").brief_for(
        ctx.run,
        request,
        &ctx.state_dir.join("request.txt"),
    );
    format!("Continue as the builder in this session; do not dispatch. {brief}")
}

pub fn table() -> StepTable {
    StepTable::new(vec![
        Step { id: "test-first", instruction: "Dispatch the builder to write a failing test for the approved plan. Format the test files with the pack's formatter before committing; the core runs the packs' format checks on them before freezing. Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Commit the change, then call done; the core runs test.command, or the test.scopes command that covers the whole change, and freezes the test files. A skip needs tests.skipReason in the ticket.", may_write: steps::may_write_test_first(), why: "The test must fail for the missing behaviour before the implementation changes.", check: test_first, dispatch: Some(test_builder) },
        Step { id: "build", instruction: "Dispatch the builder to change the implementation, not the frozen tests or test-command config. Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Commit the change, then call done; the core runs test.command, or the test.scopes command that covers the whole change, and every Appendix check itself. When the builder returns, call next and follow that packet.", may_write: &["**"], why: "The core verifies the approved outcomes instead of trusting an agent's report.", check: build, dispatch: Some(builder) },
        Step { id: "static-checks", instruction: "Call done to run the applicable language packs' static checks. If a check fails, dispatch the builder to fix it without changing frozen tests. Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Commit the change, then call done again.", may_write: &["**"], why: "Every changed language gets its pack's static checks.", check: static_checks, dispatch: None },
        Step { id: "mutation", instruction: "Call done to run mutants on the lines this change adds or edits. If any survive, dispatch the builder to add tests that kill them in new test files, or to write a reason for each in `.adlc/changes/{run}/mutation.json`. Use {\"schema\":\"adlc.mutation-notes/1\",\"explanations\":[{\"mutant\":\"<survivor id>\",\"reason\":\"<why no test can kill it>\"}]} with {mutant, reason} entries. Commit only the files you changed, with `git add -- <paths>` and then `git commit -m \"<message>\" -- <paths>`, each run alone from the repository root. Commit the change, then call done again.", may_write: steps::may_write_mutation(), why: "Changed lines need tests that catch changed behaviour, or an explanation for each survivor.", check: mutation, dispatch: Some(mutation_builder) },
    ]).expect("build steps have unique ids and short instructions")
}
fn test_builder(_: &CheckCtx) -> Option<Dispatch> {
    // The engine selects the joined brief with the same table as its instruction.
    dispatch(TEST_BRIEF)
}
fn builder(_: &CheckCtx) -> Option<Dispatch> {
    dispatch(BUILD_BRIEF)
}
fn dispatch(brief: &'static str) -> Option<Dispatch> {
    Some(Dispatch {
        role: "builder".into(),
        model: None,
        effort: None,
        brief,
        input: None,
    })
}
fn test_first(ctx: &CheckCtx) -> Outcome {
    check(ctx, "test-first", |pack| {
        // The statement may only attach proof from this check, not an earlier attempt.
        if let Err(error) = std::fs::remove_file(ctx.state_dir.join("base-proof.json"))
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Verdict::NotReady {
                message: format!("Cannot clear earlier base-proof evidence: {error}."),
                next: "Make the run folder writable, then call done.".into(),
            };
        }
        let (base, advanced) =
            match crate::signals::minimal_test_base(ctx.top, ctx.run, ctx.state_dir) {
                Ok(Some(base)) => base,
                Ok(None) => return steps::test_first(pack),
                Err(refusal) => {
                    return Verdict::NotReady {
                        message: refusal.message,
                        next: refusal.next,
                    };
                }
            };
        let _lock = machine_lock(pack.deadline);
        let proof = match steps::test_first_on_base(pack, &base, advanced) {
            Ok(Some(proof)) => proof,
            Ok(None) => return Verdict::Pass,
            Err(error) => return error.into(),
        };
        match save_base_proof(ctx, "test-first", &proof) {
            Ok(()) => Verdict::Pass,
            Err(error) => Verdict::NotReady {
                message: error.message,
                next: error.next,
            },
        }
    })
}

fn save_base_proof(
    ctx: &CheckCtx,
    step: &str,
    proof: &adlc_packs::base_proof::Proof,
) -> Result<(), crate::refusal::Refusal> {
    use crate::refusal::Refusal;
    let bytes = serde_json::to_vec(&proof.evidence()).map_err(|e| {
        Refusal::new(
            "evidence",
            format!("Cannot encode base-proof evidence: {e}."),
            format!("Call done to rerun {step}."),
        )
    })?;
    std::fs::write(ctx.state_dir.join("base-proof.json"), bytes).map_err(|e| {
        Refusal::new(
            "evidence",
            format!("Cannot save base-proof evidence: {e}."),
            "Make the run folder writable, then call done.",
        )
    })
}
pub(crate) fn base_proof_step() -> Step {
    Step {
        id: "base-proof",
        instruction: "The core now runs your tests on the base commit, without your changes, and then with the branch's tests. Call done.",
        may_write: steps::may_write_test_first(),
        why: "Existing work needs proof against its merge-base, not a claim that tests were written first.",
        check: base_proof,
        dispatch: None,
    }
}
fn base_proof(ctx: &CheckCtx) -> Outcome {
    use crate::refusal::Refusal;
    check(ctx, "base-proof", |pack| {
        let result = (|| -> Result<(), Refusal> {
            let base =
                crate::signals::frozen_base(ctx.top, ctx.run, ctx.state_dir)?.ok_or_else(|| {
                    Refusal::new(
                        "not-ready",
                        "This run has no checked base commit.",
                        "Restore the run's base or ask the owner to restart the run.",
                    )
                })?;
            let proof = adlc_packs::base_proof::check(pack, &base).map_err(|e| {
                if let Some(cause) = e.cause {
                    adlc_packs::trace::cause(cause);
                }
                Refusal::new(e.code(), e.message, e.next)
            })?;
            save_base_proof(ctx, "base-proof", &proof)
        })();
        match result {
            Ok(()) => Verdict::Pass,
            Err(error)
                if matches!(
                    error.code,
                    "base-proof-passes-at-head" | "base-proof-red-at-head"
                ) =>
            {
                Verdict::Refused {
                    code: error.code,
                    message: error.message,
                    next: error.next,
                }
            }
            Err(error) => Verdict::NotReady {
                message: error.message,
                next: error.next,
            },
        }
    })
}
fn build(ctx: &CheckCtx) -> Outcome {
    check_build_mode(ctx, "build", steps::build, steps::build_full)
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
            let mut pack = pack_context(ctx);
            if let Err(outcome) = statement_state(ctx, &mut pack) {
                return outcome;
            }
            match steps::built_snapshot_moved(&pack) {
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
            // Minimal has no build statement or plan. Its checked refresh above
            // supplies the current tree until the closing minimal statement.
            pack.built_tree = match adlc_evidence::subject(ctx.top, "HEAD", None) {
                Ok(subject) => Some(subject.git_tree),
                Err(error) => {
                    return Outcome::NotReady {
                        message: error.message,
                        next: error.next,
                    };
                }
            };
            return match steps::static_checks(&pack) {
                Verdict::Pass => Outcome::Pass,
                Verdict::NotReady { message, next } => Outcome::NotReady { message, next },
                Verdict::Setup { message, next } => Outcome::Setup { message, next },
                Verdict::Progressed { message, next } => Outcome::Progressed { message, next },
                Verdict::Refused {
                    code,
                    message,
                    next,
                } => Outcome::Refused(crate::refusal::Refusal::new(code, message, next)),
            };
        }
    }
    check_build_mode(
        ctx,
        "static-checks",
        steps::static_checks,
        steps::static_checks_after_review,
    )
}
fn check_build_mode(
    ctx: &CheckCtx,
    step: &str,
    scoped: fn(&Ctx) -> Verdict,
    after_review: fn(&Ctx) -> Verdict,
) -> Outcome {
    check_outcome(ctx, step, |pack| {
        let scheduled_full = crate::signals::load(ctx.state_dir).and_then(|signals| {
            let Some(signals) = signals else {
                return Ok(false);
            };
            let st = crate::state::load_from_dir(ctx.state_dir, ctx.run)?;
            Ok(crate::signals::build_after_review(
                &signals.derived.steps,
                st.open,
            ))
        });
        match scheduled_full {
            Ok(true) => pack_outcome(after_review(pack)),
            Ok(false) => pack_outcome(scoped(pack)),
            Err(refusal) => Outcome::Refused(refusal),
        }
    })
}
pub fn record_minimal(ctx: &CheckCtx) -> Outcome {
    check(ctx, "minimal", steps::record_minimal)
}
pub fn prepare_without_test_first(ctx: &CheckCtx) -> Outcome {
    check(ctx, "prepare", steps::prepare_without_test_first)
}
fn mutation(ctx: &CheckCtx) -> Outcome {
    check_outcome(
        ctx,
        "mutation",
        |pack| match adlc_packs::mutation::check_with_totals(pack) {
            Ok(totals) => Outcome::MutationPassed { totals },
            Err(verdict) => pack_outcome(verdict),
        },
    )
}
fn mutation_builder(ctx: &CheckCtx) -> Option<Dispatch> {
    let mut dispatch = dispatch(MUTATION_BRIEF)?;
    dispatch.input =
        adlc_packs::mutation::survivors(ctx.top, ctx.run, ctx.state_dir).map(|(text, file)| {
            DispatchInput {
                label: "survivors",
                text,
                file,
            }
        });
    Some(dispatch)
}
fn check(ctx: &CheckCtx, step: &str, run: impl FnOnce(&Ctx) -> Verdict) -> Outcome {
    check_outcome(ctx, step, |pack| pack_outcome(run(pack)))
}
fn check_outcome(ctx: &CheckCtx, step: &str, run: impl FnOnce(&Ctx) -> Outcome) -> Outcome {
    if !ctx.on_done {
        return Outcome::NotReady {
            message: "The core runs this check on done.".into(),
            next: "Commit the change, then call done.".into(),
        };
    }
    let mut pack = pack_context(ctx);
    let _machine_lock = if step == "base-proof" {
        let lock = machine_lock(pack.deadline);
        if step_budget_remaining(pack.deadline, std::time::Instant::now()).is_none() {
            return Outcome::NotReady {
                message: "The base proof timed out or was stopped by a signal; this is not proof."
                    .into(),
                next: "Fix the test command or reduce its runtime, then call done.".into(),
            };
        }
        lock
    } else {
        None
    };
    pack.tests_required = match crate::signals::tests_required(ctx.top, ctx.run, ctx.state_dir) {
        Ok(required) => required,
        Err(refusal) => {
            return Outcome::NotReady {
                message: refusal.message,
                next: refusal.next,
            };
        }
    };
    if matches!(
        step,
        "test-first" | "base-proof" | "build" | "static-checks" | "mutation"
    ) {
        let static_tree = match statement_state(ctx, &mut pack) {
            Ok(tree) => tree,
            Err(outcome) => return outcome,
        };
        let scheduled = match crate::signals::load(ctx.state_dir) {
            Ok(signals) => signals.map(|signals| {
                if signals
                    .derived
                    .steps
                    .iter()
                    .any(|step| step == "base-proof")
                {
                    Some("base-proof")
                } else if signals
                    .derived
                    .steps
                    .iter()
                    .any(|step| step == "test-first")
                {
                    Some("test-first")
                } else {
                    None
                }
            }),
            Err(refusal) => {
                return Outcome::NotReady {
                    message: refusal.message,
                    next: refusal.next,
                };
            }
        };
        // Fixed lifecycle fixtures do not emit statements. Real runs always
        // have checked signals, including their scheduled proof step.
        if step == "mutation" && pack.built_tree.is_none() {
            match crate::state::load_from_dir(ctx.state_dir, ctx.run) {
                Ok(state) if state.signal_base.is_some() => {
                    return Outcome::NotReady {
                        message: "This run has no passing build statement for mutation.".into(),
                        next: "Restore the passing build statement ref, or ask the owner to restart the run.".into(),
                    };
                }
                Err(refusal) => return Outcome::Refused(refusal),
                _ => {}
            }
        }
        // Mutation uses this context tree only to select and record static checks.
        if step == "mutation" && static_tree.is_some() {
            pack.built_tree = static_tree;
        }
        if !matches!(step, "test-first" | "base-proof")
            && scheduled.is_some_and(|proof| pack.tests_required || proof.is_some())
            && pack.frozen_at.is_none()
        {
            let proof = scheduled.flatten().unwrap_or("test-first");
            return Outcome::NotReady {
                message: format!("This run has no passing {proof} statement."),
                next: format!(
                    "Restore the passing {proof} statement ref, or ask the owner to restart the run with /adlc-next and finish {proof} before build."
                ),
            };
        }
    }
    if step == "base-proof" {
        let path = ctx
            .top
            .join(format!(".adlc/changes/{}/ticket.json", ctx.run));
        if let Err(error) = adlc_packs::freeze::verify_ticket(ctx.top, ctx.run, ctx.state_dir) {
            return Outcome::NotReady {
                message: error.message,
                next: error.next,
            };
        }
        let ticket = match adlc_ticket::ticket::load(&path, ctx.run) {
            Ok(ticket) => ticket,
            Err(problems) => {
                return Outcome::NotReady {
                    message: problems
                        .iter()
                        .map(|p| p.message.as_str())
                        .collect::<Vec<_>>()
                        .join("\n"),
                    next: "Restore the sealed ticket, then call done.".into(),
                };
            }
        };
        pack.existing_work = ticket.get("existingWork").map(|work| steps::ExistingWork {
            head: work["head"].as_str().unwrap_or_default().into(),
            intent_source: work["intent"]["source"].as_str().unwrap_or_default().into(),
        });
    }
    run(&pack)
}

fn pack_outcome(verdict: Verdict) -> Outcome {
    match verdict {
        Verdict::Pass => Outcome::Pass,
        Verdict::NotReady { message, next } => Outcome::NotReady { message, next },
        Verdict::Setup { message, next } => Outcome::Setup { message, next },
        Verdict::Progressed { message, next } => Outcome::Progressed { message, next },
        Verdict::Refused {
            code,
            message,
            next,
        } => Outcome::Refused(crate::refusal::Refusal::new(code, message, next)),
    }
}

fn step_budget_remaining(
    deadline: std::time::Instant,
    now: std::time::Instant,
) -> Option<std::time::Duration> {
    deadline
        .checked_duration_since(now)
        .filter(|left| !left.is_zero())
}

/// This best-effort lock spreads build load within the proof's existing budget.
fn machine_lock(deadline: std::time::Instant) -> Option<std::fs::File> {
    let warning = |error: &dyn std::fmt::Display| {
        eprintln!("Warning: continuing without the machine build lock: {error}.");
        None
    };
    let mut options = std::fs::OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = match options.open(std::env::temp_dir().join("adlc-next-heavy-step.lock")) {
        Ok(file) => file,
        Err(error) => return warning(&error),
    };
    loop {
        match file.try_lock() {
            Ok(()) => return Some(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                let Some(left) = step_budget_remaining(deadline, std::time::Instant::now()) else {
                    return warning(&"the step budget elapsed while waiting");
                };
                std::thread::sleep(left.min(std::time::Duration::from_millis(100)));
            }
            Err(error) => return warning(&error),
        }
    }
}
pub(crate) fn pack_context<'a>(ctx: &CheckCtx<'a>) -> Ctx<'a> {
    Ctx {
        top: ctx.top,
        run: ctx.run,
        run_dir: ctx.state_dir,
        deadline: std::time::Instant::now() + steps::STEP_BUDGET,
        tests_required: false,
        frozen_at: None,
        frozen_base: None,
        built_tree: None,
        existing_work: None,
    }
}
fn statement_state(ctx: &CheckCtx, pack: &mut Ctx) -> Result<Option<String>, Outcome> {
    let failure = |error: adlc_evidence::Error| Outcome::NotReady {
        message: error.message,
        next: error.next,
    };
    // tests_required validates this chain first. Minimal's refresh also uses
    // this adapter, so validate there rather than trusting parsed JSON alone.
    adlc_evidence::chain_signals(ctx.top, ctx.run).map_err(failure)?;
    let proof = match crate::signals::load(ctx.state_dir) {
        Ok(Some(signals))
            if signals
                .derived
                .steps
                .iter()
                .any(|step| step == "base-proof") =>
        {
            "base-proof"
        }
        Ok(_) => "test-first",
        Err(error) => {
            return Err(Outcome::NotReady {
                message: error.message,
                next: error.next,
            });
        }
    };
    let mut static_tree = None;
    for (_, bytes) in adlc_evidence::read_chain(ctx.top, ctx.run).map_err(failure)? {
        let statement: adlc_evidence::Statement =
            serde_json::from_slice(&bytes).map_err(|error| Outcome::NotReady {
                message: format!("Cannot read the run's statement: {error}."),
                next: "Restore the original certificate ref, then call done again.".into(),
            })?;
        if statement.predicate.result != adlc_evidence::StepResult::Pass {
            continue;
        }
        let digest = &statement.subject[0].digest;
        match statement.predicate.step.as_str() {
            step if step == proof => pack.frozen_at = Some(digest.git_commit.clone()),
            "build" | "minimal" => pack.built_tree = Some(digest.git_tree.clone()),
            "static-checks" => static_tree = Some(digest.git_tree.clone()),
            _ => {}
        }
    }
    if pack.frozen_at.is_some() {
        pack.frozen_base =
            crate::signals::frozen_base(ctx.top, ctx.run, ctx.state_dir).map_err(|refusal| {
                Outcome::NotReady {
                    message: refusal.message,
                    next: refusal.next,
                }
            })?;
    }
    Ok(static_tree)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_first_briefs_check_tool_availability_and_filter_edges() {
        for brief in [
            test_first_brief(false, false),
            test_first_brief(false, true),
            test_first_brief(true, false),
            test_first_brief(true, true),
            JOINED_TEST_INSTRUCTION,
        ] {
            for required in [
                "If a test needs an outside tool CI may not install",
                "make it skip when the tool is missing outside CI and fail when it is missing in CI",
                "Make filters reject edge values such as the bare `--`",
            ] {
                assert!(brief.contains(required), "missing {required}: {brief}");
            }
        }
    }

    #[test]
    fn joined_texts_fit_and_name_the_rules() {
        let top = crate::testutil::temp_repo("joined-texts");
        let ctx = CheckCtx {
            top: &top,
            run: "T-00000000000000000000000000",
            state_dir: &top,
            answers: &[],
            on_done: false,
            eval: None,
        };
        let mut texts = vec![
            JOINED_TEST_BRIEF.to_string(),
            JOINED_TEST_INSTRUCTION.into(),
        ];
        for joined in [false, true] {
            let brief = test_first_brief(joined, true);
            assert!(brief.contains("The command must pass on that tree alone"));
            assert_eq!(brief.contains("call done yourself"), joined);
            texts.push(brief.into());
        }
        for step in ["test-first", "build", "static-checks", "mutation"] {
            let text = builder_packet(
                &ctx,
                step,
                true,
                Some("test-first"),
                false,
                false,
                "Synthetic request",
            );
            assert!(text.starts_with("Continue as the builder in this session; do not dispatch."));
            texts.push(text);
        }
        for text in texts {
            assert!(crate::steps::word_count(&text) <= 293, "{text}");
            for required in [
                "tests, .adlc/config.json and ticket.json",
                "git add -- <paths>",
                "git commit -m \"<message>\" -- <paths>",
                "alone from the repository root",
                "Commit the change, then call done",
            ] {
                assert!(text.contains(required), "missing {required}: {text}");
            }
        }
        for brief in [
            JOINED_TEST_BRIEF,
            BUILD_BRIEF,
            STATIC_FIX_BRIEF,
            CONTINUE_MUTATION_BRIEF,
        ] {
            assert!(brief.contains("refusal says to dispatch the builder"));
            assert!(brief.contains("do that work yourself"));
        }
        for brief in [JOINED_TEST_BRIEF, BUILD_BRIEF, STATIC_FIX_BRIEF] {
            assert!(brief.contains("waiting-for-…"));
        }
        assert!(JOINED_TEST_BRIEF.contains("do not dispatch"));
        assert!(crate::steps::word_count(HAND_BACK) <= 300);
        assert!(HAND_BACK.contains("Do not dispatch and do not answer questions"));
        assert_eq!(
            builder_packet(&ctx, "build", false, Some("test-first"), false, false, ""),
            HAND_BACK
        );
        for named in ["build", "static-checks", "mutation"] {
            assert!(
                builder_packet(&ctx, "build", false, Some(named), false, false, "")
                    .starts_with("Continue as the builder")
            );
        }
        let test = builder_packet(
            &ctx,
            "test-first",
            false,
            Some("test-first"),
            false,
            false,
            "",
        );
        assert!(test.starts_with("Continue as the builder"));
        assert!(!test.contains("through build, static-checks and mutation"));
        assert!(JOINED_TEST_INSTRUCTION.contains("A skip needs tests.skipReason in the ticket."));
        for step in ["review", "second-opinion", "pull-request", ""] {
            assert_eq!(
                builder_packet(&ctx, step, true, Some("test-first"), false, false, ""),
                HAND_BACK
            );
        }
        let existing = builder_packet(&ctx, "build", false, Some("build"), true, false, "");
        assert_eq!(
            existing,
            format!(
                "Continue as the builder in this session; do not dispatch. {EXISTING_BUILD_BRIEF}"
            )
        );
        assert!(crate::steps::word_count(&existing) <= 300);
    }

    #[test]
    fn packet_instruction_and_brief_use_the_same_step_table() {
        let top = crate::testutil::temp_repo("builder-table-packet");
        let fixed = crate::engine::Engine::new(top.clone(), table());
        let started =
            fixed.handle(&json!({"session":"s","op":"start","request":"Synthetic change"}));
        let repo = crate::git::discover(&top).unwrap();
        let run = started["run"].as_str().unwrap();
        let state = crate::state::load(&repo.common_dir, run).unwrap();
        let dir = crate::state::run_dir(&repo.common_dir, run);
        std::fs::write(dir.join("signals.json"), json!({
            "base":null,"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic change"}],
            "steps":["test-first","build"],"notRun":[],"reviewers":[],"size":"standard"
        }).to_string()).unwrap();
        let builtin = crate::engine::Engine::new(top, crate::steps::builtin());
        for (engine, joined) in [(&fixed, false), (&builtin, true)] {
            let packet = engine.packet(&state, &repo).unwrap();
            assert_eq!(
                packet["instruction"]
                    .as_str()
                    .unwrap()
                    .contains("Dispatch the builder once"),
                joined
            );
            assert_eq!(
                packet["dispatch"]["brief"]
                    .as_str()
                    .unwrap()
                    .contains("call done yourself"),
                joined
            );
        }
    }

    #[test]
    fn joined_reads_only_the_current_behavior_change_signal() {
        let top = crate::testutil::temp_repo("joined-signals");
        let builtin = crate::steps::builtin();
        assert!(!joined(&top, &builtin));
        let mut signals = json!({
            "base":null,"signals":[{"id":"behavior-change","from":"request","reason":"Synthetic change"}],
            "steps":["test-first","build"],"notRun":[],"reviewers":[],"size":"standard"
        });
        std::fs::write(top.join("signals.json"), signals.to_string()).unwrap();
        assert!(joined(&top, &builtin));
        assert!(!joined(&top, &table()));
        signals["signals"].as_array_mut().unwrap().push(json!({
            "id":"sensitive-code","from":"diff","reason":"Synthetic sensitive path"
        }));
        std::fs::write(top.join("signals.json"), signals.to_string()).unwrap();
        assert!(!joined(&top, &builtin));
        signals["signals"] = json!([]);
        std::fs::write(top.join("signals.json"), signals.to_string()).unwrap();
        assert!(!joined(&top, &builtin));
    }

    #[test]
    fn builder_session_mutation_packet_carries_the_survivors() {
        let top = crate::testutil::temp_repo("builder-survivors");
        std::fs::create_dir(top.join("mutation")).unwrap();
        let mutants: Vec<_> = (0..100)
            .map(|n| {
                json!({
                    "id":format!("synthetic-{n}"),"outcome":"survived","file":"src/lib.rs",
                    "line":n + 1,"original":"true","replacement":"false"
                })
            })
            .collect();
        std::fs::write(
            top.join("mutation/result.json"),
            json!({"mutants":mutants}).to_string(),
        )
        .unwrap();
        let ctx = CheckCtx {
            top: &top,
            run: "T-00000000000000000000000000",
            state_dir: &top,
            answers: &[],
            on_done: false,
            eval: None,
        };
        let text = builder_packet(
            &ctx,
            "mutation",
            true,
            Some("test-first"),
            false,
            false,
            "Synthetic request",
        );
        for required in [
            "Continue as the builder",
            "synthetic-0",
            "adlc.mutation-notes/1",
            "{mutant, reason}",
            "survivors cut at",
            "mutation/result.json",
        ] {
            assert!(text.contains(required), "missing {required}: {text}");
        }
        assert!(crate::steps::word_count(&text) <= 300, "{text}");
    }

    #[test]
    fn base_proof_wait_for_the_lock_counts_against_the_step_budget() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let deadline = start + steps::STEP_BUDGET;
        let wait = Duration::from_secs(1);
        assert_eq!(
            step_budget_remaining(deadline, start + wait),
            Some(steps::STEP_BUDGET - wait)
        );
        assert_eq!(step_budget_remaining(deadline, deadline), None);
        assert_eq!(step_budget_remaining(deadline, deadline + wait), None);
    }

    #[test]
    fn mutation_brief_and_instruction_name_the_notes_shape() {
        let steps = table();
        let instruction = steps
            .steps()
            .iter()
            .find(|step| step.id == "mutation")
            .unwrap()
            .instruction;
        for text in [MUTATION_BRIEF, instruction] {
            for part in ["adlc.mutation-notes/1", "explanations", "{mutant, reason}"] {
                assert!(text.contains(part), "missing {part}: {text}");
            }
        }
    }

    #[test]
    fn empty_repository_run_passes_build_and_static_checks_but_refuses_a_forged_base() {
        let top = crate::testutil::temp_repo("empty-repository-build");
        let engine = crate::engine::Engine::new(top.clone(), crate::steps::build_steps());
        let started = engine.handle(
            &json!({"session":"empty-repository", "op":"start", "request":"Synthetic change"}),
        );
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let dir = crate::state::run_dir(&repo.common_dir, run);
        let empty_base = adlc_packs::changes::base(&dir).unwrap();
        let signals = json!({
            "base":null,"startHead":null,"signals":[],
            "steps":["test-first","build","static-checks"],
            "notRun":[],"reviewers":[],"size":"standard"
        })
        .to_string();
        std::fs::write(dir.join("signals.json"), &signals).unwrap();
        use sha2::{Digest, Sha256};
        let mut state = crate::state::load(&repo.common_dir, run).unwrap();
        state.signal_base = Some(crate::state::SignalBase {
            base: None,
            start_head: None,
        });
        state.signals_sha256 = Some(format!("{:x}", Sha256::digest(signals.as_bytes())));
        crate::state::save_atomic(&dir, &state).unwrap();
        let changes = top.join(format!(".adlc/changes/{run}"));
        std::fs::create_dir_all(&changes).unwrap();
        let mut ticket: serde_json::Value = serde_json::from_str(include_str!(
            "../../adlc-ticket/tests/fixtures/tickets/good/basic.json"
        ))
        .unwrap();
        ticket["id"] = json!(run);
        std::fs::write(changes.join("ticket.json"), ticket.to_string()).unwrap();
        std::fs::write(changes.join("spec.md"), "# Checks\n\n## Intent\nSynthetic checks.\n\n## Done when\nFirst outcome.\nSecond outcome.\n\n## Out of scope\n\n---\n\n## Appendix\n### Checks\nCheck 1: `git --version`\nCheck 2: `git --version`\n").unwrap();
        std::fs::write(
            top.join(".adlc/config.json"),
            json!({
                "test":{"command":"git diff --no-index --quiet -- .git/red-a .git/red-b"},
                "staticChecks":{"rust/clippy":"git --version","rust/format":"git --version"}
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(top.join(".git/red-a"), "red").unwrap();
        std::fs::write(top.join(".git/red-b"), "green").unwrap();
        std::fs::create_dir_all(top.join("tests")).unwrap();
        std::fs::write(top.join("tests/new.rs"), "// frozen test\n").unwrap();
        adlc_packs::freeze::accept_planner_ticket(&top, run, &dir).unwrap();
        crate::git::git(&top, &["add", "."]).unwrap();
        crate::git::git(&top, &["commit", "--quiet", "-m", "Synthetic tests"]).unwrap();
        let ctx = CheckCtx {
            eval: None,
            top: &top,
            run,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        };
        assert!(matches!(test_first(&ctx), Outcome::Pass));
        let subject = adlc_evidence::subject(&top, "HEAD", None).unwrap();
        let frozen_at = subject.git_commit.clone();
        adlc_evidence::append_local(
            &top,
            run,
            adlc_evidence::Statement {
                _type: adlc_evidence::STATEMENT_TYPE.into(),
                predicate_type: adlc_evidence::PREDICATE_TYPE.into(),
                subject: vec![adlc_evidence::Subject {
                    name: "change".into(),
                    digest: subject,
                }],
                predicate: adlc_evidence::Predicate {
                    eval: false,
                    ticket: run.into(),
                    step: "test-first".into(),
                    result: adlc_evidence::StepResult::Pass,
                    signals: vec![],
                    reviewers: vec![],
                    missing_capabilities: vec![],
                    evidence: vec![],
                    tool: adlc_evidence::Tool {
                        version: "fixture".into(),
                        policy: None,
                    },
                    previous: None,
                    time: adlc_evidence::timestamp(),
                },
            },
            &adlc_evidence::Signer::Unsigned,
        )
        .unwrap();
        std::fs::write(top.join(".git/red-b"), "red").unwrap();
        let outcome = build(&ctx);
        assert!(matches!(outcome, Outcome::Pass), "{outcome:?}");
        let outcome = static_checks(&ctx);
        assert!(matches!(outcome, Outcome::Pass), "{outcome:?}");
        assert_eq!(
            crate::signals::frozen_base(&top, run, &dir).unwrap(),
            Some(empty_base)
        );
        std::fs::write(dir.join("base"), frozen_at).unwrap();
        for outcome in [build(&ctx), static_checks(&ctx)] {
            assert!(
                matches!(outcome, Outcome::NotReady { ref message, .. }
                    if message.contains("saved signal baseline")),
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn frozen_base_uses_the_saved_run_start_and_refuses_a_changed_cache() {
        let top = crate::testutil::temp_repo("checked-frozen-base");
        let commit = || {
            assert!(
                std::process::Command::new("git")
                    .args(["commit", "--allow-empty", "--quiet", "-m", "fixture"])
                    .current_dir(&top)
                    .status()
                    .unwrap()
                    .success()
            );
            adlc_evidence::subject(&top, "HEAD", None)
                .unwrap()
                .git_commit
        };
        let base = commit();
        let engine = crate::engine::Engine::new(top.clone(), crate::steps::build_steps());
        let started = engine
            .handle(&json!({"session":"checked-base", "op":"start", "request":"Synthetic change"}));
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let dir = crate::state::run_dir(&repo.common_dir, run);
        let start = commit();
        let signals = json!({
            "base":base,"startHead":start,"signals":[],"steps":["test-first","build"],
            "notRun":[],"reviewers":[],"size":"standard"
        })
        .to_string();
        std::fs::write(dir.join("signals.json"), &signals).unwrap();
        std::fs::write(dir.join("base"), &start).unwrap();
        use sha2::{Digest, Sha256};
        let mut state = crate::state::load(&repo.common_dir, run).unwrap();
        state.signal_base = Some(crate::state::SignalBase {
            base: Some(base.clone()),
            start_head: Some(start.clone()),
        });
        state.signals_sha256 = Some(format!("{:x}", Sha256::digest(signals.as_bytes())));
        crate::state::save_atomic(&dir, &state).unwrap();
        assert_eq!(
            crate::signals::frozen_base(&top, run, &dir).unwrap(),
            Some(start)
        );
        std::fs::write(dir.join("base"), base).unwrap();
        let refusal = crate::signals::frozen_base(&top, run, &dir).unwrap_err();
        assert!(
            refusal.message.contains("saved signal baseline"),
            "{refusal:?}"
        );
        assert!(refusal.next.contains("new run"), "{refusal:?}");
    }

    #[test]
    fn build_refuses_a_missing_passing_test_first_statement() {
        let top = crate::testutil::temp_repo("missing-test-first-statement");
        assert!(
            std::process::Command::new("git")
                .args(["commit", "--allow-empty", "--quiet", "-m", "fixture"])
                .current_dir(&top)
                .status()
                .unwrap()
                .success()
        );
        let engine = crate::engine::Engine::new(top.clone(), crate::steps::build_steps());
        let started = engine.handle(
            &json!({"session":"missing-statement", "op":"start", "request":"Synthetic change"}),
        );
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let dir = crate::state::run_dir(&repo.common_dir, run);
        let signals = json!({
            "base":null,"signals":[],"steps":["test-first","build"],
            "notRun":[],"reviewers":[],"size":"standard"
        })
        .to_string();
        std::fs::write(dir.join("signals.json"), &signals).unwrap();
        use sha2::{Digest, Sha256};
        let mut state = crate::state::load(&repo.common_dir, run).unwrap();
        state.signal_base = Some(crate::state::SignalBase {
            base: None,
            start_head: None,
        });
        state.signals_sha256 = Some(format!("{:x}", Sha256::digest(signals.as_bytes())));
        crate::state::save_atomic(&dir, &state).unwrap();
        adlc_evidence::not_run(&adlc_evidence::NotRun {
            repo: &top,
            ticket: run,
            step: "test-first",
            reason: "Synthetic pending step",
            signals: &[],
            signer: &adlc_evidence::Signer::Unsigned,
        })
        .unwrap();
        let outcome = build(&CheckCtx {
            eval: None,
            top: &top,
            run,
            state_dir: &dir,
            answers: &[],
            on_done: true,
        });
        assert!(
            matches!(outcome, Outcome::NotReady { ref message, ref next }
            if message.contains("passing test-first statement") && next.contains("test-first")),
            "{outcome:?}"
        );
    }

    #[test]
    fn prepare_without_test_first_cannot_override_a_behavior_signal() {
        let top = crate::testutil::temp_repo("signals-prepare-required");
        let engine = crate::engine::Engine::new(top.clone(), crate::steps::build_steps());
        let started = engine.handle(&json!({"session":"prepare-required", "op":"start", "request":"Synthetic behavior change"}));
        let run = started["run"].as_str().unwrap();
        let repo = crate::git::discover(&top).unwrap();
        let dir = crate::state::run_dir(&repo.common_dir, run);
        let bytes = json!({
            "base":null,"signals":[{"id":"behavior-change","from":"request","reason":"changes behavior"}],
            "steps":["plan","test-first","build"],"notRun":[],"reviewers":[],"size":"standard"
        }).to_string();
        std::fs::write(dir.join("signals.json"), &bytes).unwrap();
        use sha2::{Digest, Sha256};
        let mut state = crate::state::load(&repo.common_dir, run).unwrap();
        state.signal_base = Some(crate::state::SignalBase {
            base: None,
            start_head: None,
        });
        state.signals_sha256 = Some(format!("{:x}", Sha256::digest(bytes.as_bytes())));
        crate::state::save_atomic(&dir, &state).unwrap();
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
        adlc_packs::freeze::accept_planner_ticket(&top, run, &dir).unwrap();
        let ctx = CheckCtx {
            eval: None,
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
