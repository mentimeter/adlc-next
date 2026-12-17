//! The builder's report on `done` at `build` that a test outside the change fails (contract
//! §6, "A test outside the change fails"), or that the approved plan needs a change to a file
//! that the builder keeps unchanged (contract §6, "A locked file in the plan").
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState},
};
use std::path::Path;

/// The longest report that `done build` takes.
pub(crate) const REPORT_LIMIT: usize = 2000;

/// The files that the builder briefs tell the builder to keep unchanged. A report that names
/// one of them can be a locked-file report. The briefs, not this list, set what stays locked.
pub(crate) const LOCKED_FILES: [&str; 2] = [".adlc/config.json", "ticket.json"];

/// The owner's choice for a locked-file report that ends this run, so that the owner can
/// commit the change and start again as existing work.
pub(crate) const EXISTING_WORK: &str = "existing-work";
/// The owner's choice for a locked-file report that drops the change from this run.
pub(crate) const DROP: &str = "drop";

/// The `build` handover question for the builder's report: its text and, when the core
/// recommends an answer, that answer and why.
pub(crate) struct ReportQuestion {
    pub(crate) text: String,
    pub(crate) recommended: Option<(String, String)>,
    /// The options when they are not `retry` and `stop`.
    pub(crate) options: Option<Vec<String>>,
}

/// The owner's question for the builder's report. A report that names a locked file asks
/// about that file, unless the last `build` check at HEAD failed only in tests outside the
/// change: then the report is a test report that happens to name the file.
pub(crate) fn question(
    repo: &Repo,
    st: &RunState,
    report: &str,
) -> Result<ReportQuestion, Refusal> {
    let tested = report_text(repo, st, report);
    let named = locked_files(report);
    if tested.is_ok() || named.is_empty() {
        return tested;
    }
    locked_file_text(st, report, &named)
}

/// The locked files that `report` names, in the order of [`LOCKED_FILES`].
fn locked_files(report: &str) -> Vec<&'static str> {
    LOCKED_FILES
        .into_iter()
        .filter(|file| report.contains(file))
        .collect()
}

/// The owner's question for the builder's report that the approved plan needs a change to a
/// locked file (contract §6, "A locked file in the plan"). After the owner chose `drop`, the
/// core asks no more: the builder builds the rest without the change.
fn locked_file_text(
    st: &RunState,
    report: &str,
    named: &[&str],
) -> Result<ReportQuestion, Refusal> {
    let files = backticked(
        &named
            .iter()
            .map(|file| file.to_string())
            .collect::<Vec<_>>(),
    );
    if st
        .answers
        .iter()
        .any(|answer| answer.question == "handover-build" && answer.text.trim() == DROP)
    {
        return Err(Refusal::new(
            "not-ready",
            format!("The owner chose to drop the change to {files} from this run."),
            "Keep .adlc/config.json and ticket.json unchanged. Build the rest of the approved plan, then call done. The owner adds the dropped change in a separate config-only run.",
        ));
    }
    let block = crate::engine::handover::text_block(report);
    Ok(ReportQuestion {
        text: format!(
            "The builder reports that the approved plan needs a change to {files}. Every builder keeps the locked files unchanged, so the builder did not change them and did not look for a way around the rule. It needs your decision before build can go on.\n\nReport:\n\n{block}\n\nWhich files stay locked does not change, and no answer skips a check: build passes only when its test command and every done-when check pass. A change to the rule itself goes into its own issue, never into this run.\n\nReply with one choice:\n\n- `{EXISTING_WORK}`: end this run. Commit the change yourself on this branch, then start again as existing work; the new run takes the branch's commits as its change.\n- `{DROP}`: the builder goes on at build without the change. Add the change later in a separate config-only run for existing work. Choose it only when no done-when check needs the change.\n- `stop`: end the run."
        ),
        recommended: None,
        options: Some(vec![EXISTING_WORK.into(), DROP.into(), "stop".into()]),
    })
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
    let base = crate::base_tests::handover_text(&dir, &failure.untouched);
    Ok(ReportQuestion {
        text: format!(
            "The test command at build failed in tests that this run did not write or change: {tests}. They are outside the change. When the core can name such tests, it runs them once more, alone, before it asks; a test that passes then does not reach you. The builder reports that its change does not cause this failure. It did not change those tests. It needs your decision before build can go on.\n\n{base}\n\nReport:\n\n{block}\n\nNo answer skips a check: build passes only when its test command and every done-when check pass. To fix the test, fix it on the base branch in a separate pull request. If the cause is this machine or its setup, fix that instead. In your reply, you can say in your own words why the test fails, for example that it fails on the base branch too; the decision record keeps your words.\n\nReply with one choice:\n\n- `retry`: the builder goes on at build. Choose it only when the fix reaches this run, such as a fixed machine.\n- `stop`: end the run. Start a new run once the fix is on the base branch."
        ),
        recommended: Some((
            "retry".into(),
            "The failed tests are outside the change, so load or setup on this machine can cause the failure. A retry runs every check again and skips none.".into(),
        )),
        options: None,
    })
}

/// The sentence for the `build` handover of tests that failed before the change: whether
/// the base test run of the run base failed in the same targets (contract §6, "Tests that
/// failed before the change").
pub(crate) fn before_change_base_text(repo: &Repo, st: &RunState) -> String {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let untouched = failure_at_head(repo, &dir)
        .map(|failure| failure.untouched)
        .unwrap_or_default();
    crate::base_tests::handover_text(&dir, &untouched)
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
