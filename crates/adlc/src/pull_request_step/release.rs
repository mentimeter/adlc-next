//! Releasing the hold of a finished run's pull request (contract §6, "`pull-request`: a held
//! pull request"). The owner's words set `pullRequest.hold` to false for the run. ADLC then
//! reopens the run at `pull-request` only, on the certified commit, and the normal step opens
//! the pull request, or edits the one that is already open for the branch.
use crate::git::Repo;
use crate::refusal::Refusal;
use crate::run_settings::Parsed;
use crate::settings::Settings;
use crate::state::{self, RunState, RunStatus, WaitingFor};
use crate::steps::StepTable;
use serde_json::json;
use std::path::Path;

/// Whether `parsed` releases the hold of this finished, held run: its last `pullRequest.hold`
/// change leaves the run with no hold. An eval run keeps its policy, so it never releases.
pub(crate) fn asked(st: &RunState, parsed: &Parsed) -> bool {
    if st.eval || st.status != RunStatus::Finished || !st.pull_request_held {
        return false;
    }
    let Some(change) = parsed
        .asked
        .iter()
        .rfind(|change| change.key == "pullRequest.hold")
    else {
        return false;
    };
    match change.value.as_str() {
        "false" => true,
        crate::run_settings::NORMAL => {
            let others: Vec<_> = st
                .overrides
                .iter()
                .filter(|o| o.key != change.key)
                .cloned()
                .collect();
            !Settings::load_for_run(false)
                .unwrap_or_default()
                .with_run(&others)
                .pull_request_hold
        }
        _ => false,
    }
}

/// The patch id of `head` against origin's default branch, with the run's data left out.
/// `None` when origin has no default branch, the commits do not join, or the change has no
/// patch id.
fn patch_digest(top: &Path, run: &str, head: &str) -> Option<adlc_evidence::Digest> {
    let base = match adlc_evidence::default_base(top).ok()? {
        adlc_evidence::DefaultBase::Found(reference) => {
            crate::rebase::commit_of(top, reference).ok().flatten()?
        }
        _ => return None,
    };
    adlc_evidence::subject(top, head, Some(adlc_evidence::Change { base: &base, run })).ok()
}

/// What the release opens the pull request on: the certified commit, or a clean rebase of
/// the same patch that needs a new certificate first.
struct Target {
    head: String,
    recertify: bool,
}

/// The commit the release opens the pull request on. `HEAD` and the run's branch must both
/// hold it: the certified commit, or a same-patch rebase of the certified change. Any other
/// moved head refuses with the next action.
fn release_target(top: &Path, run: &str, branch: Option<&str>) -> Result<Target, Refusal> {
    let not_certified = || {
        Refusal::new(
            "pull-request-release",
            format!("Run {run} has no certificate, so adlc-next cannot open its pull request."),
            "Tell the owner the run has no certified commit to open a pull request for. They can start a new run.",
        )
    };
    let chain = adlc_evidence::read_chain(top, run).map_err(|_| not_certified())?;
    let statement: adlc_evidence::Statement = chain
        .last()
        .and_then(|(_, bytes)| serde_json::from_slice(bytes).ok())
        .ok_or_else(not_certified)?;
    if !["certificate", "minimal"].contains(&statement.predicate.step.as_str()) {
        return Err(not_certified());
    }
    let certified = statement
        .subject
        .first()
        .map(|subject| subject.digest.git_commit.clone())
        .filter(|sha| super::valid_commit(sha))
        .ok_or_else(not_certified)?;
    let Some(branch) = branch else {
        return Err(not_certified());
    };
    let head = super::read_git(top, &["rev-parse", "HEAD"])?;
    let branch_head = super::read_git(top, &["rev-parse", &format!("refs/heads/{branch}")])?;
    if head == certified && branch_head == certified {
        return Ok(Target {
            head,
            recertify: false,
        });
    }
    // A clean rebase replays the certified change onto another base. Its commit and tree
    // change, but its patch id stays the same.
    if head == branch_head
        && head != certified
        && statement.predicate.step == "certificate"
        && let Some(patch) = statement
            .subject
            .first()
            .and_then(|subject| subject.digest.patch_id.as_deref())
        && patch_digest(top, run, &head)
            .and_then(|digest| digest.patch_id)
            .is_some_and(|now| now == patch)
    {
        return Ok(Target {
            head,
            recertify: true,
        });
    }
    Err(Refusal::new(
        "pull-request-moved",
        format!(
            "HEAD moved past the certified commit {certified} of run {run}, so adlc-next cannot open its pull request."
        ),
        format!(
            "Tell the owner. To open it, they put branch `{branch}` back on {certified} and check it out (review the newer commits before git reset), then ask again. Or they start a new run for the newer commits."
        ),
    ))
}

/// The commit the release opens the pull request on, when `HEAD` and the run's branch both
/// hold it. Otherwise a refusal that names the next action.
pub fn certified_head(top: &Path, run: &str, branch: Option<&str>) -> Result<String, Refusal> {
    Ok(release_target(top, run, branch)?.head)
}

/// Reopens the finished, held run at `pull-request` only. No other step runs again. A run whose
/// hold left `pull-request` out of its schedule gets the step scheduled after its last step.
pub(crate) fn reopen(repo: &Repo, st: &mut RunState, table: &StepTable) -> Result<(), Refusal> {
    // The branch first: on another branch, HEAD names that branch's commit.
    if repo.branch.as_deref() != st.branch.as_deref() {
        return Err(Refusal::new(
            "pull-request-release",
            "The checkout is not on the run's branch.",
            format!(
                "Check out branch `{}`, then ask again.",
                st.branch.as_deref().unwrap_or_default()
            ),
        ));
    }
    let target = release_target(&repo.top, &st.run, st.branch.as_deref())?;
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let steps = state::step_ids(&dir).unwrap_or_default();
    if st.open == steps.len() && steps.last().map(String::as_str) == Some("pull-request") {
        // The records of the step's held pass must not answer for the new pass.
        crate::dispatch_state::clear_at_open(&dir, st.open - 1).map_err(|error| {
            Refusal::new(
                "state-io",
                format!("Cannot reset the step's dispatch records: {error}."),
                "Make the run folder writable, then call next.",
            )
        })?;
        st.open -= 1;
    } else if st.open + 1 == steps.len() && steps.last().map(String::as_str) == Some("pull-request")
    {
        // An earlier release scheduled the step and then failed before the run reopened.
    } else {
        crate::signals::schedule_pull_request(repo, st, table)?;
    }
    st.status = RunStatus::Open;
    st.waiting_for = WaitingFor::Agent;
    st.certificate_deferred = target.recertify;
    st.pull_request_held = false;
    st.questions.clear();
    st.counted_refusal = None;
    st.flail.remove("pull-request");
    st.rerun_failures.remove("pull-request");
    st.setup_refusals.remove("pull-request");
    st.waits.remove("pull-request");
    // The log line is a record only; the reopened state is what counts.
    let _ = state::append_log(
        &dir,
        &json!({"ts":crate::engine::now_millis(),"event":"pull-request-released","commit":target.head}),
    );
    Ok(())
}
