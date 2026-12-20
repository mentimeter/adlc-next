//! The builder's report on `done` at `build` that a test outside the change fails (contract
//! §6, "A test outside the change fails").
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState},
};
use std::path::Path;

/// The longest report that `done build` takes.
pub(crate) const REPORT_LIMIT: usize = 2000;

/// The `build` handover question for the builder's report: its text and, when the core
/// recommends an answer, that answer and why.
pub(crate) struct ReportQuestion {
    pub(crate) text: String,
    pub(crate) recommended: Option<(String, String)>,
}

/// The owner's question for the builder's report that a test outside the change fails. The
/// core asks only when the record of the last `build` check at HEAD names failed tests, and
/// each of them is outside the run's change and outside the tests of `test-first`.
pub(crate) fn report_text(
    repo: &Repo,
    st: &RunState,
    report: &str,
) -> Result<ReportQuestion, Refusal> {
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
    // Only the same tests failing on the exact base is evidence that a retry fails the same
    // way. Without it, the core does not guess a cause and recommends nothing.
    let recommended = base.same_tests.then(|| {
        (
            "stop".to_string(),
            "The same tests failed in the base test run of this run's base, and this run cannot fix them. A retry runs them again on that base, so they fail the same way until a fix reaches this run.".to_string(),
        )
    });
    let base = base.text;
    Ok(ReportQuestion {
        text: format!(
            "The test command at build failed in tests that this run did not write or change: {tests}. They are outside the change. When the core can name such tests, it runs them once more, alone, before it asks; a test that passes then does not reach you. The builder reports that its change does not cause this failure. It did not change those tests. It needs your decision before build can go on.\n\n{base}\n\nReport:\n\n{block}\n\nNo answer skips a check: build passes only when its test command and every done-when check pass. To fix the test, fix it on the base branch in a separate pull request. If the cause is this machine or its setup, fix that instead. In your reply, you can say in your own words why the test fails, for example that it fails on the base branch too; the run record keeps your words.\n\nReply with one choice:\n\n- `retry`: the builder goes on at build. Choose it only when the fix reaches this run, such as a fixed machine.\n- `stop`: end the run. Start a new run once the fix is on the base branch."
        ),
        recommended,
    })
}

/// The sentence for the `build` handover of tests that failed before the change: whether
/// the base test run of the run base failed in the same tests (contract §6, "Tests that
/// failed before the change").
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
