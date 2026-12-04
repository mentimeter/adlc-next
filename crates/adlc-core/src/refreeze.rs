//! Owner-confirmed changes to frozen tests at `build` (contract §6, "Re-freezing at build").
//!
//! 1. Unlock: the owner confirms the reason and the frozen tests that may change.
//! 2. Accept: after the builder commits, the owner confirms the exact diff.
//! 3. Re-freeze: `done build` proves the new tests still fail on the code frozen at
//!    `test-first`, freezes them again and records a new `test-first` statement.
use crate::remote_run::one_line;
use crate::{
    git::Repo,
    refusal::Refusal,
    state::{self, RunState},
    steps::{CheckCtx, StepTable},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::Path;

/// The `confirm` kind for both stages.
pub(crate) const KIND: &str = "refreeze-tests";
const MAX_FILES: usize = 50;
/// The evidence file `statements::record` attaches to the next `test-first` statement.
pub(crate) const EVIDENCE_FILE: &str = "refreeze.json";

/// An owner's permission to change frozen tests at `build`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Refreeze {
    /// Why the frozen test is wrong, in the owner's confirmation.
    pub reason: String,
    /// The frozen test files the builder may change, sorted.
    pub files: Vec<String>,
    /// Subject commit of the `test-first` statement that froze them.
    pub previous: String,
    /// Digest of the change the owner accepted, once they saw its diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted: Option<String>,
    /// The grant and the cut diff, when the human gate policy accepted the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<adlc_evidence::RefreezePolicy>,
    /// `prompt` when the owner confirmed a stage through the native question prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

fn refused(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Refusal {
    Refusal::new(code, message, next)
}

fn evidence_error(error: adlc_evidence::Error) -> Refusal {
    refused("evidence", error.message, error.next)
}

const ASK_AGAIN: &str = "Ask the owner again with the `confirm` action, kind `refreeze-tests`.";

/// The run folder, when the run is open at `build` after `test-first`.
fn at_build(repo: &Repo, st: &RunState) -> Result<std::path::PathBuf, Refusal> {
    let dir = state::run_dir(&repo.common_dir, &st.run);
    if state::step_id(&dir, st.open).as_deref() != Some("build") {
        return Err(refused(
            "confirmation-step",
            "Frozen tests can change only while the run is at build.",
            "Call next to see the current step.",
        ));
    }
    if !froze_at_test_first(&dir)? {
        return Err(refused(
            "refreeze-unavailable",
            "Only a run that froze its tests at test-first can change them at build.",
            "Ask the owner to stop this run with the `confirm` action, kind `stop`, and start a new one.",
        ));
    }
    Ok(dir)
}

/// Whether the run in `dir` froze its tests at `test-first`, without `base-proof`.
/// Only such a run can change its frozen tests at `build`.
fn froze_at_test_first(dir: &Path) -> Result<bool, Refusal> {
    let steps = crate::signals::load(dir)?
        .map(|signals| signals.derived.steps)
        .unwrap_or_default();
    Ok(steps.iter().any(|step| step == "test-first") && !steps.iter().any(|s| s == "base-proof"))
}

/// The longest frozen-test report that `done build` takes.
pub(crate) const REPORT_LIMIT: usize = 2000;

/// The `build` handover question for the builder's report: its text and, when the core
/// recommends an answer, that answer and why.
pub(crate) struct ReportQuestion {
    pub(crate) text: String,
    pub(crate) recommended: Option<(String, String)>,
}

/// The owner's question for the builder's report that a test it may not change is wrong
/// (contract §6, "A frozen test is wrong" and "A test outside the change fails"). The
/// frozen-test question is asked only when the record of the last `build` check at HEAD
/// names a failed frozen test, or names no failure at HEAD at all.
pub(crate) fn report_text(
    repo: &Repo,
    st: &RunState,
    report: &str,
) -> Result<ReportQuestion, Refusal> {
    if let Some(refreeze) = &st.refreeze {
        return Err(refused(
            "refreeze-unlocked",
            format!(
                "The owner already allowed changing these frozen tests: {}.",
                refreeze.files.join(", ")
            ),
            "Change only those tests, commit them, then call done. When done refuses refreeze-pending, ask the owner to accept the change.",
        ));
    }
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let block = crate::engine::handover::text_block(report);
    let failure = failure_at_head(repo, &dir);
    if let Some(failure) = failure.as_ref().filter(|f| f.only_untouched()) {
        let mut names = failure.untouched.clone();
        names.extend(failure.tests.untouched.iter().cloned());
        let tests = backticked(&names);
        let base = crate::base_tests::handover_text(&dir, &failure.untouched);
        return Ok(ReportQuestion {
            text: format!(
                "The test command at build failed in tests that this run did not freeze or change: {tests}. They are outside the change and are not frozen tests. When the core can name such tests, it runs them once more, alone, before it asks; a test that passes then does not reach you. The builder reports that its change does not cause this failure. It did not change those tests. It needs your decision before build can go on.\n\n{base}\n\nReport:\n\n{block}\n\nNo answer skips a check: build passes only when its test command and every done-when check pass. To fix the test, fix it on the base branch in a separate pull request. If the cause is this machine or its setup, fix that instead. In your reply, you can say in your own words why the test fails, for example that it fails on the base branch too; the decision record keeps your words.\n\nReply with one choice:\n\n- `retry`: the builder goes on at build. Choose it only when the fix reaches this run, such as a fixed machine.\n- `stop`: end the run. Start a new run once the fix is on the base branch."
            ),
            recommended: Some((
                "retry".into(),
                "The failed tests are outside the change and not frozen, so load or setup on this machine can cause the failure. A retry runs every check again and skips none.".into(),
            )),
        });
    }
    if let Some(failure) = failure.as_ref().filter(|f| !f.any_frozen()) {
        let mut names = failure.changed.clone();
        names.extend(failure.tests.changed.iter().cloned());
        return Err(refused(
            "not-ready",
            format!(
                "The last build check at HEAD failed in no frozen test. It failed in tests that this run's change adds or edits: {}.",
                backticked(&names)
            ),
            "Fix the change or those tests so they pass, then call done. Report a frozen test only when a frozen test fails.",
        ));
    }
    let intro = "The builder reports that a frozen test is wrong. It did not change the test. It needs your decision before build can go on.";
    let route = if froze_at_test_first(&dir)? {
        "To let the builder fix the test, allow a re-freeze of that test first: the agent asks you for it with the test files and the reason. Then reply `retry`. The builder changes only the tests you allowed, and you accept their diff before they freeze again."
    } else {
        "This run proved its tests at base-proof, so its frozen tests cannot change. To fix a test, reply `stop` and start a new run."
    };
    Ok(ReportQuestion {
        text: format!(
            "{intro}\n\nReport:\n\n{block}\n\n{route}\n\nReply with one choice:\n\n- `retry`: the builder goes on at build. The frozen tests stay as they are unless you confirmed a re-freeze.\n- `stop`: end the run."
        ),
        recommended: None,
    })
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

/// Subject commit of the last passing `test-first` statement.
fn previous_freeze(repo: &Repo, run: &str) -> Result<String, Refusal> {
    let mut previous = None;
    for (_, bytes) in adlc_evidence::read_chain(&repo.top, run).map_err(evidence_error)? {
        let statement: adlc_evidence::Statement =
            serde_json::from_slice(&bytes).map_err(|error| {
                refused(
                    "evidence",
                    format!("Cannot read the run's statement: {error}."),
                    "Restore the original certificate ref, then retry.",
                )
            })?;
        if statement.predicate.step == "test-first"
            && statement.predicate.result == adlc_evidence::StepResult::Pass
            && let Some(subject) = statement.subject.first()
        {
            previous = Some(subject.digest.git_commit.clone());
        }
    }
    previous.ok_or_else(|| {
        refused(
            "refreeze-unavailable",
            "This run has no passing test-first statement.",
            "Restore the passing test-first statement ref, or ask the owner to restart the run.",
        )
    })
}

/// Frozen test files: every frozen path except the config and the ticket.
fn frozen_tests(dir: &Path, run: &str) -> Result<Vec<String>, Refusal> {
    let ticket = format!(".adlc/changes/{run}/ticket.json");
    Ok(adlc_packs::freeze::frozen_paths(dir)
        .map_err(|error| refused("not-ready", error.message, error.next))?
        .into_iter()
        .filter(|path| path != ".adlc/config.json" && *path != ticket)
        .collect())
}

/// The frozen tests that differ between `previous` and HEAD, with their blob ids.
fn changed(
    repo: &Repo,
    dir: &Path,
    run: &str,
    previous: &str,
) -> Result<Vec<(String, String, String)>, Refusal> {
    let tests = frozen_tests(dir, run)?;
    let before =
        adlc_evidence::regular_blobs(&repo.top, previous, &tests).map_err(evidence_error)?;
    let after = adlc_evidence::regular_blobs(&repo.top, "HEAD", &tests).map_err(evidence_error)?;
    let mut changed = Vec::new();
    for path in tests {
        let (Some(old), new) = (before.get(&path), after.get(&path)) else {
            continue;
        };
        match new {
            None => {
                return Err(refused(
                    "not-ready",
                    format!(
                        "Frozen test `{path}` was deleted or is no longer a regular file; a re-freeze may change a frozen test but not remove it."
                    ),
                    "Restore the test file, commit, then call done.",
                ));
            }
            Some(new) if new != old => changed.push((path, old.clone(), new.clone())),
            Some(_) => {}
        }
    }
    Ok(changed)
}

fn file_list(files: &[String]) -> String {
    files
        .iter()
        .map(|file| format!("- {}", one_line(file)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Check an unlock request and describe it for the owner.
pub(crate) fn unlock(
    repo: &Repo,
    st: &RunState,
    params: &Value,
    reason: &str,
) -> Result<(String, Refreeze), Refusal> {
    let dir = at_build(repo, st)?;
    let previous = previous_freeze(repo, &st.run)?;
    let frozen = frozen_tests(&dir, &st.run)?;
    let next = format!(
        "Pass params.files: the frozen test files to change, from: {}.",
        frozen.join(", ")
    );
    let Some(list) = params["files"].as_array().filter(|list| {
        !list.is_empty() && list.len() <= MAX_FILES && list.iter().all(Value::is_string)
    }) else {
        return Err(refused(
            "bad-request",
            format!("A re-freeze unlock needs 1 to {MAX_FILES} frozen test file names."),
            next,
        ));
    };
    let mut files: Vec<String> = list
        .iter()
        .filter_map(|file| file.as_str().map(str::to_owned))
        .collect();
    files.sort();
    files.dedup();
    if let Some(file) = files.iter().find(|file| !frozen.contains(file)) {
        return Err(refused(
            "bad-request",
            format!("`{file}` is not a frozen test of this run."),
            next,
        ));
    }
    let detail = format!(
        "Run: {}\nStep: build\nFrozen at test-first: {}\nFrozen tests to change:\n{}\n\nThe builder may then change only these frozen tests. The ticket and the config stay frozen. After the change is committed, you see its diff and confirm again. The core freezes the tests again only if they still fail on the code frozen at test-first. The certificate records the reason.\n\nReason: {}",
        st.run,
        previous,
        file_list(&files),
        one_line(reason),
    );
    Ok((
        detail,
        Refreeze {
            reason: reason.into(),
            files,
            previous,
            accepted: None,
            policy: None,
            source: None,
        },
    ))
}

/// Check an accept request: a committed change to unlocked tests. Returns the detail
/// with the diff, the detail without it, and the change digest.
pub(crate) fn accept(
    repo: &Repo,
    st: &RunState,
    note: &str,
) -> Result<(String, String, String), Refusal> {
    let dir = at_build(repo, st)?;
    let Some(refreeze) = st.refreeze.as_ref() else {
        return Err(refused(
            "refreeze-not-unlocked",
            "The owner has not allowed a change to frozen tests in this run.",
            "Call confirm with kind `refreeze-tests`, a reason and params.files, the frozen tests to change.",
        ));
    };
    if previous_freeze(repo, &st.run)? != refreeze.previous {
        return Err(refused(
            "confirmation-stale",
            "The tests were frozen again after the owner allowed the change.",
            ASK_AGAIN,
        ));
    }
    crate::statements::require_clean(repo, "build", crate::statements::DONE_CLEAN_NEXT)?;
    let change = changed(repo, &dir, &st.run, &refreeze.previous)?;
    if change.is_empty() {
        return Err(refused(
            "refreeze-no-change",
            "No frozen test has a committed change yet.",
            "Ask the builder to change and commit the allowed tests, then call confirm with kind `refreeze-tests` again without params.files.",
        ));
    }
    let files: Vec<String> = change.iter().map(|(path, _, _)| path.clone()).collect();
    if let Some(file) = files.iter().find(|file| !refreeze.files.contains(file)) {
        return Err(refused(
            "not-ready",
            format!(
                "Frozen `{file}` changed, but the owner allowed changes only to {}.",
                refreeze.files.join(", ")
            ),
            format!(
                "Restore `{file}`, commit, then call confirm again with kind `refreeze-tests` without params.files. To change it too, ask the owner to allow it with kind `refreeze-tests` and params.files."
            ),
        ));
    }
    let digest = adlc_evidence::refreeze_digest(&change);
    let shown = adlc_evidence::refreeze_cut_diff(&repo.top, &refreeze.previous, "HEAD", &files);
    let command = format!(
        "git diff {} HEAD -- {}",
        refreeze.previous,
        files
            .iter()
            .map(|file| one_line(file))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let head = format!(
        "Run: {}\nStep: build\nChange digest: {digest}\nChanged frozen tests:\n{}\nSee the whole diff with: {command}\nThe core freezes these tests again only if they still fail on the code frozen at test-first.\nReason: {}\nNote: {}",
        st.run,
        file_list(&files),
        one_line(&refreeze.reason),
        one_line(note),
    );
    Ok((
        format!("{head}\n\n{shown}"),
        format!("{head}\n\nThe diff is not shown here. Read it with the command above."),
        digest,
    ))
}

/// Save a confirmed stage. The caller holds the run lock and checked the snapshot.
pub(crate) fn confirmed(repo: &Repo, st: &mut RunState, pending: &Value) -> Result<Value, Refusal> {
    let stale = || {
        refused(
            "confirmation-stale",
            "The run or its tests changed after the confirmation was shown.",
            "Request a new confirmation with the `confirm` action, kind `refreeze-tests`.",
        )
    };
    let params = &pending["params"];
    if params.get("files").is_some() {
        let reason = params["reason"].as_str().ok_or_else(stale)?;
        let (_, refreeze) = unlock(repo, st, params, reason)?;
        let reply =
            json!({"ok":true,"run":st.run,"refreeze":{"stage":"unlock","files":refreeze.files}});
        st.refreeze = Some(refreeze);
        Ok(reply)
    } else {
        let (_, _, digest) = accept(repo, st, "")?;
        if pending["planDigest"].as_str() != Some(digest.as_str()) {
            return Err(stale());
        }
        let reply = json!({"ok":true,"run":st.run,"refreeze":{"stage":"accept","digest":digest}});
        let refreeze = st.refreeze.as_mut().ok_or_else(stale)?;
        refreeze.accepted = Some(digest);
        // An owner's accept is the owner's; the policy path records its own after this.
        refreeze.policy = None;
        Ok(reply)
    }
}

/// Paths the guard lets the builder change at `build`.
pub(crate) fn unlocked(st: &RunState, step: &str) -> Vec<String> {
    match (&st.refreeze, step) {
        (Some(refreeze), "build") => refreeze.files.clone(),
        _ => Vec::new(),
    }
}

/// At `done build`: freeze the accepted tests again before the build checks.
/// Returns a notice when it froze them. A `not-ready` refusal counts as a try.
pub(crate) fn apply(
    repo: &Repo,
    st: &mut RunState,
    table: &StepTable,
    ctx: &CheckCtx,
    mode: Option<&crate::eval::EvalMode>,
) -> Result<Option<String>, Refusal> {
    let Some(refreeze) = st.refreeze.clone() else {
        return Ok(None);
    };
    let dir = at_build(repo, st)?;
    if previous_freeze(repo, &st.run)? != refreeze.previous {
        st.refreeze = None;
        return Err(refused(
            "confirmation-stale",
            "The tests were frozen again after the owner allowed the change.",
            ASK_AGAIN,
        ));
    }
    let change = changed(repo, &dir, &st.run, &refreeze.previous)?;
    if change.is_empty() {
        return Ok(None);
    }
    let files: Vec<String> = change.iter().map(|(path, _, _)| path.clone()).collect();
    let digest = adlc_evidence::refreeze_digest(&change);
    if refreeze.accepted.as_deref() != Some(digest.as_str()) {
        let message = if refreeze.accepted.is_some() {
            "The frozen tests changed after the owner accepted the change."
        } else {
            "The frozen tests changed, and the owner has not seen this change yet."
        };
        return Err(refused(
            "refreeze-pending",
            message,
            "Ask the owner to accept the change: call confirm with kind `refreeze-tests` and a short note as the reason, without params.files. Show the page, then call done.",
        ));
    }
    let pack = crate::build_steps::pack_context(ctx);
    adlc_packs::base_proof::refreeze(&pack, &refreeze.previous, &refreeze.files).map_err(
        |error| {
            if let Some(cause) = error.cause {
                adlc_packs::trace::cause(cause);
            }
            refused("not-ready", error.message, error.next)
        },
    )?;
    let head = crate::statements::head(repo)?;
    let evidence = adlc_evidence::RefreezeEvidence {
        schema: adlc_evidence::REFREEZE_SCHEMA.into(),
        reason: refreeze.reason.clone(),
        previous: refreeze.previous.clone(),
        head,
        files: files.clone(),
        digest,
        policy: refreeze.policy.clone(),
        source: refreeze.source.clone(),
    };
    let write = |path: &Path, bytes: &[u8]| {
        std::fs::write(path, bytes).map_err(|error| {
            refused(
                "evidence",
                format!("Cannot save the re-freeze evidence: {error}."),
                "Make the run folder writable, then call done.",
            )
        })
    };
    let remove = |name: &str| match std::fs::remove_file(dir.join(name)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(refused(
            "evidence",
            format!("Cannot clear {name}: {error}."),
            "Make the run folder writable, then call done.",
        )),
        _ => Ok(()),
    };
    // The new statement may attach only this re-freeze, not earlier base-proof evidence.
    remove("base-proof.json")?;
    write(
        &dir.join(EVIDENCE_FILE),
        &serde_json::to_vec(&evidence).expect("re-freeze evidence serializes"),
    )?;
    let recorded = crate::statements::record(repo, st, "test-first", table, None, mode, None);
    remove(EVIDENCE_FILE)?;
    let recorded = recorded?;
    st.refreeze = None;
    let mut notice = format!(
        "The owner's change to {} passed: the tests still fail on the code frozen at test-first, so the core froze them again and recorded test-first.",
        files.join(", ")
    );
    if let Some(extra) = recorded.notice {
        notice.push(' ');
        notice.push_str(&extra);
    }
    Ok(Some(notice))
}
