//! The builder's report on `done` at `build` that a test outside the change fails (contract
//! §6, "A test outside the change fails") and the unified `handover-build` choices for
//! remaining build failures (contract §6, "Build failure: fix or continue").
use crate::{
    base_tests::{BaseDiagnosisKind, BaseEvidence},
    engine::now_millis,
    git::Repo,
    refusal::Refusal,
    state::{self, BuildFixScope, RefusalFacts, RunState},
};
use std::path::Path;

/// The longest report that `done build` takes.
pub(crate) const REPORT_LIMIT: usize = 2000;

/// The `handover-build` question: its text, accepted option words, and optional recommendation.
pub(crate) struct ReportQuestion {
    pub(crate) text: String,
    pub(crate) options: Vec<String>,
    pub(crate) recommended: Option<(String, String)>,
}

/// The step ids remaining in the run after `st.open`.
pub(crate) fn later_steps(repo: &Repo, st: &RunState) -> Vec<String> {
    state::step_ids(&state::run_dir(&repo.common_dir, &st.run))
        .map(|ids| ids.into_iter().skip(st.open + 1).collect())
        .unwrap_or_default()
}

/// Whether `handover-build` can offer `continue` to carry the failure through remaining safe
/// phases: a signal-driven run with at least one step after `build`.
pub(crate) fn can_continue_build(repo: &Repo, st: &RunState, signal_driven: bool) -> bool {
    signal_driven && !later_steps(repo, st).is_empty()
}

/// Builds the explicit fix scope for a build failure from the saved refusal facts, failed-test
/// record, and local git file search.
pub(crate) fn fix_scope_for_build(
    repo: &Repo,
    st: &RunState,
    facts: Option<&RefusalFacts>,
) -> BuildFixScope {
    fix_scope_for_step(repo, st, "build", facts)
}

/// [`fix_scope_for_build`] for a check step.
pub(crate) fn fix_scope_for_step(
    repo: &Repo,
    st: &RunState,
    step: &str,
    facts: Option<&RefusalFacts>,
) -> BuildFixScope {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let mut tests: Vec<String> = Vec::new();
    if let Some(facts) = facts {
        for name in &facts.tests {
            if !tests.contains(name) {
                tests.push(name.clone());
            }
        }
    }
    if step == "build"
        && let Some(failure) = failure_at_head(repo, &dir)
    {
        for name in failure
            .tests
            .untouched
            .iter()
            .chain(&failure.tests.changed)
            .chain(&failure.tests.frozen)
            .chain(&failure.untouched)
            .chain(&failure.changed)
            .chain(&failure.frozen)
        {
            if !tests.contains(name) {
                tests.push(name.clone());
            }
        }
    }
    tests.sort();
    tests.dedup();
    tests.truncate(adlc_evidence::CONTINUED_FAILURE_TESTS_LIMIT);
    let files = crate::repeat_failure::failed_test_files(&repo.top, &dir, step);
    let command = facts.and_then(|f| f.command.clone()).or_else(|| {
        adlc_packs::failed_tests::last(&dir).and_then(|record| {
            if record["step"].as_str() != Some(step) {
                return None;
            }
            record["commands"]
                .as_array()?
                .first()?
                .get("command")?
                .as_str()
                .map(str::to_owned)
        })
    });
    BuildFixScope {
        tests,
        files,
        command,
        approved_at: now_millis(),
    }
}

/// Human-readable description of an explicit `fix` scope.
pub(crate) fn scope_phrase(scope: &BuildFixScope) -> String {
    let shown_tests: Vec<String> = scope
        .tests
        .iter()
        .take(5)
        .map(|name| format!("`{name}`"))
        .collect();
    let more_tests = match scope.tests.len().saturating_sub(5) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    let shown_files: Vec<String> = scope
        .files
        .iter()
        .take(5)
        .map(|file| format!("`{file}`"))
        .collect();
    let more_files = match scope.files.len().saturating_sub(5) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    match (!shown_tests.is_empty(), !shown_files.is_empty()) {
        (true, true) => format!(
            "the failing tests ({}{more_tests}) in {}{more_files}",
            shown_tests.join(", "),
            shown_files.join(", ")
        ),
        (true, false) => format!("the failing tests ({}{more_tests})", shown_tests.join(", ")),
        (false, true) => format!(
            "the failing test files ({}{more_files})",
            shown_files.join(", ")
        ),
        (false, false) => match scope.command.as_deref() {
            Some(command) if !command.contains('`') && command.len() <= 200 => {
                format!("the failing build command (`{command}`)")
            }
            _ => "the failing build check".to_string(),
        },
    }
}

/// Guidance appended to the `build` packet after the owner explicitly approves `fix`.
pub(crate) fn fix_scope_notice(scope: &BuildFixScope) -> String {
    format!(
        "The owner approved `fix` at step `build` with explicit scope: investigate and fix {}. Commit the fix and call done; every build and merge check still runs.",
        scope_phrase(scope)
    )
}

/// Recommends an action that fits the combined base evidence. A known base failure never gets
/// a blind `retry` recommendation; unknown, target-only, stale, or passed-base evidence never
/// gets a made-up cause or blind recommendation.
fn recommendation_for(
    base: &BaseEvidence,
    can_continue: bool,
    move_possible: bool,
) -> Option<(String, String)> {
    if base.kind != BaseDiagnosisKind::SameNamedTests {
        return None;
    }
    let move_hint = if move_possible {
        " A move onto a newer base is possible now with `adlc-next move`."
    } else {
        ""
    };
    if can_continue {
        Some((
            "continue".to_string(),
            format!(
                "The same tests failed in the base evidence for this run's exact base (persistent base failure). Continuing keeps build recorded as failed and runs the remaining safe phases; a retry runs them again on the same base until a fix reaches this run.{move_hint}"
            ),
        ))
    } else {
        Some((
            "stop".to_string(),
            format!(
                "The same tests failed in the base evidence for this run's exact base (persistent base failure), and this run cannot fix them. A retry runs them again on that base, so they fail the same way until a fix reaches this run.{move_hint}"
            ),
        ))
    }
}

/// Combined local + CI base evidence for a `build` handover.
pub(crate) fn build_base_evidence(
    repo: &Repo,
    st: &RunState,
    facts: Option<&RefusalFacts>,
) -> BaseEvidence {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let (targets, mut tests) = failure_at_head(repo, &dir)
        .map(|failure| {
            let mut tests = failure.tests.untouched;
            if tests.is_empty() {
                tests.extend(failure.tests.changed);
                tests.extend(failure.tests.frozen);
            }
            let mut targets = failure.untouched;
            if targets.is_empty() {
                targets.extend(failure.changed);
                targets.extend(failure.frozen);
            }
            (targets, tests)
        })
        .unwrap_or_default();
    if tests.is_empty()
        && let Some(facts) = facts
    {
        tests = facts.tests.clone();
    }
    crate::base_tests::handover_evidence(&dir, &targets, &tests)
}

/// The base verdict name of the tree at HEAD, when the core saved one.
fn current_base_verdict(repo: &Repo, dir: &Path) -> Option<String> {
    let tree = adlc_evidence::subject(&repo.top, "HEAD", None)
        .ok()?
        .git_tree;
    adlc_packs::base_failures::verdict_at(dir, &tree).map(|(verdict, _)| verdict)
}

/// The base verdict of the tree at HEAD, as one sentence for a `build` handover.
pub(crate) fn build_base_verdict_text(repo: &Repo, dir: &Path) -> Option<String> {
    let tree = adlc_evidence::subject(&repo.top, "HEAD", None)
        .ok()?
        .git_tree;
    let (verdict, reason) = adlc_packs::base_failures::verdict_at(dir, &tree)?;
    let sentence = match verdict.as_str() {
        "same-complete" | "same-narrow" => {
            "the failed tests fail the same way on the run base, before the change.".to_string()
        }
        "passes-on-base" => {
            "the failed tests pass on the run base with the same git setup, so this change can cause them.".to_string()
        }
        "differs" => {
            "the run base gives another failure line or result for the failed tests.".to_string()
        }
        _ => match reason {
            Some(reason) => format!("the core has no usable base verdict: {reason}."),
            None => "the core has no usable base result.".to_string(),
        },
    };
    Some(format!("The base verdict is `{verdict}`: {sentence}"))
}

/// Rewrites a standard `handover-build` question to include combined base evidence (when
/// `include_base_evidence` is true), explicit-scope `fix` (when `offer_fix` is true), and
/// `continue` through remaining safe phases (when `can_continue` is true), plus an
/// evidence-fitted recommendation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decorate_build_handover(
    repo: &Repo,
    st: &RunState,
    text: String,
    facts: &RefusalFacts,
    can_continue: bool,
    offer_fix: bool,
    include_base_evidence: bool,
    offer_rerun: bool,
) -> ReportQuestion {
    const CHOICES_HEADER: &str = "\nReply with one choice:\n\n";
    let (chat, mut out, retry_line) = match crate::owner_message::split_rendered(&text) {
        Some((chat, details)) => {
            let retry = details
                .lines()
                .find_map(|line| line.strip_prefix("- `retry`: "))
                .unwrap_or("run the build checks again.")
                .to_string();
            let mut body = details;
            if let Some(at) = body.find(CHOICES_HEADER) {
                body.truncate(at);
            }
            (Some(chat), body.trim_end().to_string(), retry)
        }
        None => match text.split_once(CHOICES_HEADER) {
            Some((body, tail)) => {
                let retry = tail
                    .lines()
                    .find_map(|line| line.strip_prefix("- `retry`: "))
                    .unwrap_or("run the build checks again.");
                (None, body.trim_end().to_string(), retry.to_string())
            }
            None => (
                None,
                text.trim_end().to_string(),
                "run the build checks again.".to_string(),
            ),
        },
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let base = build_base_evidence(repo, st, Some(facts));
    let verdict_at_head = current_base_verdict(repo, &dir);
    let move_possible = crate::base_move::prepare(repo, &dir, st, false).is_ok();
    let scope = fix_scope_for_build(repo, st, Some(facts));
    let later = later_steps(repo, st);
    let later_names = later
        .iter()
        .map(|id| format!("`{id}`"))
        .collect::<Vec<_>>()
        .join(", ");

    let red_suite = matches!(
        facts.cause.as_deref(),
        Some("test-failed")
            | Some(adlc_packs::steps::UNCHANGED_FAILURE_CAUSE)
            | Some(adlc_packs::steps::OWNER_AFTER_CAUSE)
    );
    let plan_revision = facts.cause.as_deref() == Some(crate::round_scope::PLAN_CAUSE);
    if include_base_evidence && !out.contains(&base.text) {
        out.push_str("\n\n");
        out.push_str(&base.text);
    }
    if include_base_evidence
        && let Some(verdict) = build_base_verdict_text(repo, &dir)
        && !out.contains(&verdict)
    {
        out.push_str("\n\n");
        out.push_str(&verdict);
    }
    let mut options = Vec::new();
    let mut bullets = Vec::new();
    if offer_fix && !plan_revision {
        options.push("fix".to_string());
        bullets.push(format!(
            "- `fix`: let the agent investigate and fix {} inside this run. Replying `fix` approves that explicit scope; every build and merge check still runs, and editing an existing test outside the plan still needs approval.",
            scope_phrase(&scope)
        ));
    }
    // The core never offers to carry a red test suite or a round that needs a plan change
    // through the later phases.
    if can_continue && !red_suite && !plan_revision {
        options.push("continue".to_string());
        bullets.push(format!(
            "- `continue`: record `build` as failed (never passed) and carry the failure through the remaining safe phases ({later_names}). Any phase that cannot run on the failed tree is reported as incomplete, the pull request stays a draft, and the gate stays red."
        ));
    }
    if offer_rerun && red_suite {
        options.push("rerun".to_string());
        bullets.push(
            "- `rerun`: run the build checks once more on this unchanged tree. Choose it when the failed tests look flaky."
                .to_string(),
        );
    }
    options.push("retry".to_string());
    if move_possible {
        bullets.push(format!(
            "- `retry`: {retry_line} {}",
            crate::repeat_failure::move_choice(&st.run)
        ));
    } else {
        bullets.push(format!("- `retry`: {retry_line}"));
    }
    // Only the proof files do not match the approved records, or the feedback round needs a
    // plan revision: the owner may change the plan (contract §11.2, "Proof files and the
    // inventory"; contract §6, "Plan revision in a feedback round").
    if crate::round_scope::offers_revise_plan(Some(facts)) {
        options.push(crate::file_reconcile::REVISE_PLAN.to_string());
        bullets.push(crate::file_reconcile::REVISE_PLAN_LINE.to_string());
    }
    options.push("stop".to_string());
    bullets.push(format!(
        "- `stop`: end the run. Commits stay on the branch, and `adlc-next resume --run {}` can resume later.",
        st.run
    ));
    out.push_str(CHOICES_HEADER);
    out.push_str(&bullets.join("\n"));

    let recommended = if plan_revision {
        None
    } else if offer_fix && verdict_at_head.as_deref() == Some("passes-on-base") {
        Some((
            "fix".to_string(),
            "The failed tests pass on the run base with the same git setup, so this change causes them. Fix the change in this run.".to_string(),
        ))
    } else {
        recommendation_for(&base, can_continue && !red_suite, move_possible)
    };
    let text = match chat {
        Some(chat) => crate::owner_message::fold(&chat, &out),
        None => out,
    };
    ReportQuestion {
        text,
        options,
        recommended,
    }
}

/// Builds a [`adlc_evidence::ContinuedFailure`] record for a check step whose failure was
/// continued, by the owner's `continue` or by the core under `test.onFailure: "flag"`.
pub(crate) fn continued_failure_record(
    repo: &Repo,
    st: &RunState,
    step: &str,
    owner_reply: Option<&str>,
    decider: &str,
    flagged: bool,
    report: Option<&str>,
) -> Result<adlc_evidence::ContinuedFailure, Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let subject = adlc_evidence::subject(&repo.top, "HEAD", None)
        .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
    let base = adlc_packs::changes::base(&dir)
        .map_err(|error| Refusal::new("evidence", error.message, error.next))?;
    let saved = st
        .counted_refusal
        .as_ref()
        .filter(|saved| saved.step == step);
    let facts = saved.and_then(|s| s.facts.as_ref());
    let scope = fix_scope_for_step(repo, st, step, facts);
    let cause = facts
        .and_then(|f| f.cause.clone())
        .or_else(|| Some(default_step_cause(step).into()));
    let mut raw_summary = saved
        .map(|s| s.message.as_str())
        .filter(|msg| !msg.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            adlc_packs::failed_tests::last(&dir).and_then(|record| {
                if record["step"].as_str() != Some(step) {
                    return None;
                }
                let first = record["commands"].as_array()?.first()?;
                let cmd = first["command"].as_str()?;
                let exit = first["exit"].as_str().unwrap_or("failure");
                Some(format!("Check `{cmd}` failed with {exit}."))
            })
        })
        .unwrap_or_else(|| {
            if scope.tests.is_empty() {
                format!("Step `{step}` failed and {decider} chose `continue`.")
            } else {
                format!(
                    "Step `{step}` failed in {} and {decider} chose `continue`.",
                    backticked(&scope.tests[..scope.tests.len().min(10)])
                )
            }
        });
    if let Some(report) = report.map(str::trim).filter(|report| !report.is_empty()) {
        raw_summary.push_str("\n\nThe builder reported:\n\n");
        raw_summary.push_str(report);
    }
    let summary = adlc_evidence::continued_failure_text(
        &adlc_evidence::scrub(&raw_summary, &[]),
        adlc_evidence::CONTINUED_FAILURE_SUMMARY_BYTES,
    );
    let owner_reply = owner_reply
        .map(str::trim)
        .filter(|reply| !reply.is_empty())
        .map(|reply| {
            adlc_evidence::continued_failure_text(
                &adlc_evidence::scrub(reply, &[]),
                adlc_evidence::CONTINUED_FAILURE_REPLY_BYTES,
            )
        });
    Ok(adlc_evidence::ContinuedFailure {
        schema: adlc_evidence::CONTINUED_FAILURE_SCHEMA.into(),
        step: step.into(),
        tree: subject.git_tree,
        base,
        cause,
        tests: scope.tests,
        summary,
        owner_reply,
        command: scope.command,
        flagged,
    })
}

/// The one message for the owner when the core carries a failed check through the remaining
/// safe steps under `test.onFailure: "flag"` (contract §6, "Build failure: the core goes on").
/// It asks nothing and names the move command for a fix that reaches the default branch.
pub(crate) fn continued_message(
    step: &str,
    run: &str,
    limit: Option<crate::stop_point::Limit>,
    why: &str,
    notice: Option<&str>,
    report_command: Option<&str>,
    first_flagged: bool,
) -> String {
    let mut text = why.trim().to_owned();
    if let Some(limit) = limit {
        text.push(' ');
        text.push_str(&crate::stop_point::limit_sentence(limit));
    }
    text.push_str(&format!(
        " ADLC recorded step `{step}` as failed and goes on through the remaining safe steps. No check passed: the gate stays red and CI decides."
    ));
    if first_flagged {
        text.push_str("\n\nADLC flagged this failed check and continues; it will not ask you about failed checks again in this run.");
    }
    if let Some(command) = report_command
        .map(str::trim)
        .filter(|command| !command.is_empty())
    {
        text.push_str(&format!(
            "\n\nThe builder's blocker report names this command: `{}`.",
            command.replace('`', "'")
        ));
    }
    if let Some(notice) = notice.map(str::trim).filter(|notice| !notice.is_empty()) {
        text.push_str("\n\n");
        text.push_str(notice);
    }
    text.push_str(&format!(
        "\n\nWhen a fix for the failure is on the default branch, move the run onto it: run `adlc-next move --run {run}` in a terminal. ADLC asks you nothing now."
    ));
    crate::owner_message::OwnerNote::new("ADLC recorded a failed check and went on.")
        .line("A check in this run failed and stays recorded as failed.")
        .line("The run goes on through the remaining safe checks.")
        .detail(text)
        .finish("test_report.continued")
        .render()
}

/// The default refusal cause of a step that failed a check.
fn default_step_cause(step: &str) -> &'static str {
    match step {
        "test-first" => adlc_packs::steps::TIMED_OUT_CAUSE,
        "base-proof" => "base-proof-base-red",
        "static-checks" => "static-check-failed",
        "mutation" => "baseline-failed",
        _ => "test-failed",
    }
}

/// What ADLC does with the builder's report of a failed test outside the change.
pub(crate) enum ReportOutcome {
    /// Ask the owner, as before (contract §6, "A test outside the change fails").
    Question(ReportQuestion),
    /// The failed tests pass on the run base, so the report counts as a try.
    PassesOnBase { message: String, next: String },
    /// ADLC records `build` as failed and goes on, with no question.
    GoOn {
        why: String,
        message: String,
        fallback: ReportQuestion,
    },
}

/// The owner's question for the builder's report that a test outside the change fails. The
/// core asks only when the record of the last `build` check at HEAD names failed tests, and
/// each of them is outside the run's change and outside the tests of `test-first`.
pub(crate) fn report_text(
    repo: &Repo,
    st: &RunState,
    report: &str,
    signal_driven: bool,
) -> Result<ReportOutcome, Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let Some(failure) = failure_at_head(repo, &dir) else {
        return Err(Refusal::new(
            "not-ready",
            "The last build check at HEAD recorded no failed test.",
            "Call done to run the build check. Report a test only when the check fails in a test outside the change.",
        ));
    };
    if !failure.unclassified.is_empty() {
        return Err(Refusal::new(
            "not-ready",
            format!(
                "The last build check at HEAD failed, but it recorded no test outside the change. {}",
                adlc_packs::steps::unclassified_text(&failure.unclassified)
            ),
            format!(
                "Fix the failure so the test command passes, then call done.{}",
                adlc_packs::steps::UNCLASSIFIED_NEXT
            ),
        ));
    }
    if !failure.only_untouched() {
        let mut names = failure.frozen.clone();
        names.extend(failure.changed.iter().cloned());
        names.extend(failure.tests.frozen.iter().cloned());
        names.extend(failure.tests.changed.iter().cloned());
        return Err(Refusal::new(
            "not-ready",
            format!(
                "The last build check at HEAD failed in tests that this run wrote or changed: {}.",
                backticked(&names)
            ),
            "Fix the change or those tests so they pass, then call done. A test that this run wrote at test-first may change when it is wrong.",
        ));
    }
    let mut names = failure.untouched.clone();
    names.extend(failure.tests.untouched.iter().cloned());
    let tests = backticked(&names);
    let block = crate::engine::handover::text_block(report);
    let base =
        crate::base_tests::handover_evidence(&dir, &failure.untouched, &failure.tests.untouched);
    let git_context = crate::repeat_failure::context(repo, &dir, st, "build");
    let move_possible = crate::base_move::prepare(repo, &dir, st, false).is_ok();
    let scope = fix_scope_for_build(repo, st, None);
    let recommended = recommendation_for(&base, false, move_possible);
    let base_text = base.text;

    let mut options = vec!["fix".to_string()];
    let mut choices = vec![format!(
        "- `fix`: let the agent investigate and fix {} inside this run. Replying `fix` approves that explicit scope; every build and merge check still runs, and editing an existing test outside the plan still needs approval.",
        scope_phrase(&scope)
    )];
    options.push("retry".to_string());
    choices.push(format!(
        "- `retry`: the builder goes on at build. Choose it only when the fix reaches this run, such as a fixed machine. {}",
        crate::repeat_failure::move_choice(&st.run)
    ));
    options.push("stop".to_string());
    choices.push(format!(
        "- `stop`: end the run. Start a new run once the fix is on the base branch, or run `adlc-next resume --run {}` to resume later.",
        st.run
    ));

    let details = format!(
        "The test command at build failed in tests that this run did not write or change: {tests}. They are outside the change. When the core can name such tests, it runs them once more, alone, before it asks; a test that passes then does not reach you. An untouched test can still fail because of the change. The builder reports a hypothesis that its change does not cause this failure; treat that report as unverified, not a proven cause. It did not change those tests. It needs your decision before build can go on.\n\n{base_text}\n\n{git_context}\n\nReport (unverified hypothesis):\n\n{block}\n\nNo answer skips a check: build passes only when its test command and every done-when check pass. To fix the test outside this run, fix it on the base branch in a separate pull request. If the cause is this machine or its setup, fix that instead. In your reply, you can say in your own words why the test fails, for example that it fails on the base branch too; the run record keeps your words.\n\nReply with one choice:\n\n{}",
        choices.join("\n")
    );
    let reply = recommended
        .as_ref()
        .map(|(word, _)| word.as_str())
        .unwrap_or("retry");
    let fallback = ReportQuestion {
        text: crate::owner_message::OwnerNote::new(
            "ADLC needs your decision: a test outside fails.",
        )
        .line("The failing test is outside your change.")
        .line(crate::owner_message::safe_line())
        .reply(reply)
        .detail(details)
        .finish("test_report.report_question")
        .render(),
        options,
        recommended,
    };
    let tree = adlc_evidence::subject(&repo.top, "HEAD", None)
        .ok()
        .map(|subject| subject.git_tree);
    let verdict = tree
        .as_deref()
        .and_then(|tree| adlc_packs::base_failures::verdict_at(&dir, tree));
    let verdict_name = verdict
        .as_ref()
        .map_or("no-verdict", |(verdict, _)| verdict.as_str());
    let verdict_reason = verdict
        .as_ref()
        .and_then(|(_, reason)| reason.as_deref())
        .map(|reason| format!(" ({reason})"))
        .unwrap_or_default();
    if verdict_name == "passes-on-base" {
        return Ok(ReportOutcome::PassesOnBase {
            message: format!(
                "The last build check at HEAD failed in tests that this run did not write or change: {tests}. The failed tests pass on the run base with the same git setup, so this change can cause them. Fix the change so the tests pass."
            ),
            next: "Fix the change so the tests pass, then call done.".into(),
        });
    }
    let go_on = signal_driven
        && !later_steps(repo, st).is_empty()
        && matches!(verdict_name, "same-narrow" | "differs" | "no-verdict");
    if go_on {
        let why = format!(
            "The last build check at HEAD failed in tests outside the change: {tests}. The base verdict is `{verdict_name}`{verdict_reason}."
        );
        let message = format!(
            "{why}\n\nThe builder's report is an unverified hypothesis:\n\n{block}\n\nFix the test on the default branch, then run `adlc-next move --run {}` to move this run onto it. ADLC asks you nothing now.",
            st.run
        );
        return Ok(ReportOutcome::GoOn {
            why,
            message,
            fallback,
        });
    }
    Ok(ReportOutcome::Question(fallback))
}

/// The sentence for the `build` handover of tests that failed before the change: whether
/// the base test run and required CI of the run base failed in the same tests (contract §6,
/// "Tests that failed before the change").
pub(crate) fn before_change_base_text(repo: &Repo, st: &RunState) -> String {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let (targets, tests) = failure_at_head(repo, &dir)
        .map(|failure| (failure.untouched, failure.tests.untouched))
        .unwrap_or_default();
    crate::base_tests::handover_evidence(&dir, &targets, &tests).text
}

/// `names` in backticks, joined with commas.
fn backticked(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The record of the last `build` check's failure, when it ran on the tree at HEAD.
fn failure_at_head(repo: &Repo, dir: &Path) -> Option<adlc_packs::test_failure::TestFailure> {
    let tree = adlc_evidence::subject(&repo.top, "HEAD", None)
        .ok()?
        .git_tree;
    adlc_packs::test_failure::last(dir, &tree)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continued_message_fits_the_owner_note_shape() {
        let text = continued_message(
            "build",
            "T-example",
            None,
            "Step `build` failed a check: the test command failed.",
            Some("A notice."),
            None,
            true,
        );
        assert!(
            crate::owner_message::validate_rendered(&text).is_empty(),
            "{text}"
        );
        assert!(
            text.contains("ask the agent to move the run onto it"),
            "{text}"
        );
        assert!(!text.contains("adlc-next "), "{text}");
        let base = BaseEvidence {
            text: String::new(),
            same_tests: true,
            kind: BaseDiagnosisKind::SameNamedTests,
        };
        let (word, reason) = recommendation_for(&base, true, true).expect("a recommendation");
        assert_eq!(word, "continue");
        assert!(
            reason
                .contains("You can move the run onto a newer base now. Ask the agent to move it."),
            "{reason}"
        );
        assert!(!reason.contains("adlc-next "), "{reason}");
        let (word, reason) = recommendation_for(&base, false, false).expect("a recommendation");
        assert_eq!(word, "stop");
        assert!(!reason.contains("Ask the agent to move it"), "{reason}");
    }
}
