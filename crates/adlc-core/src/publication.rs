//! Keep pending publication durable across unchecked steps and retries.
use std::path::Path;

use crate::{
    git::{self, Repo},
    refusal::Refusal,
    state::RunState,
};

fn failure(error: adlc_evidence::Error) -> Refusal {
    Refusal::new("evidence", error.message, error.next)
}

pub(crate) fn publish(repo: &Repo, st: &mut RunState) -> Result<(), Refusal> {
    // A push to evidence refs changes no local ref: keep the snapshot that publication read.
    let local = adlc_evidence::publish_to(&repo.top, &st.run, st.publication).map_err(failure)?;
    if has_origin(repo)? {
        st.published_refs = local;
    }
    Ok(())
}

/// The config key that turns the branch mirror off.
pub(crate) const BRANCH_MIRROR_KEY: &str = "publication.branchMirror";

/// The config key that chooses when ADLC pushes the run branch at `done`.
pub(crate) const PUSH_RUN_BRANCH_KEY: &str = "publication.pushRunBranch";

/// A `config` refusal for `key`, whose next action names the values it takes.
fn config_error(what: &str, key: &str, values: &str) -> Refusal {
    Refusal::new(
        "config",
        format!(".adlc/config.json: {what}"),
        format!("Set {key} to {values}, or remove it, in .adlc/config.json. Then retry."),
    )
    .for_owner()
}

const BRANCH_MIRROR_VALUES: &str = "true or false";
const PUSH_RUN_BRANCH_VALUES: &str = "\"cloud\", true or false";

/// The `publication` object of the working tree's `.adlc/config.json`. `None` when the file
/// or the object is absent. Refuses an unreadable file and unknown keys.
fn publication_fields(
    top: &Path,
    key: &str,
    values: &str,
) -> Result<Option<serde_json::Map<String, serde_json::Value>>, Refusal> {
    let bad = |what: &str| config_error(what, key, values);
    let text = match adlc_paths::config::read_regular_to_string(&top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(bad(&format!("cannot read the file: {error}."))),
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|error| bad(&format!("invalid JSON: {error}.")))?;
    let Some(publication) = value.get("publication") else {
        return Ok(None);
    };
    let Some(fields) = publication.as_object() else {
        return Err(bad("publication must be an object."));
    };
    if let Some(other) = fields
        .keys()
        .find(|name| !matches!(name.as_str(), "branchMirror" | "pushRunBranch"))
    {
        return Err(bad(&format!(
            "publication.{other} is not a setting; publication holds only branchMirror and pushRunBranch."
        )));
    }
    Ok(Some(fields.clone()))
}

/// Whether the repository allows the branch mirror: `publication.branchMirror`
/// in the working tree's `.adlc/config.json`. Absent means allowed.
pub(crate) fn branch_mirror_allowed(top: &Path) -> Result<bool, Refusal> {
    let Some(fields) = publication_fields(top, BRANCH_MIRROR_KEY, BRANCH_MIRROR_VALUES)? else {
        return Ok(true);
    };
    match fields.get("branchMirror") {
        None => Ok(true),
        Some(serde_json::Value::Bool(allowed)) => Ok(*allowed),
        Some(_) => Err(config_error(
            "publication.branchMirror must be true or false.",
            BRANCH_MIRROR_KEY,
            BRANCH_MIRROR_VALUES,
        )),
    }
}

/// When ADLC pushes the run branch at `done`: `publication.pushRunBranch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushRunBranch {
    /// Only in a Claude Code cloud session. The default.
    Cloud,
    Always,
    Never,
}

/// Reads `publication.pushRunBranch`: `"cloud"` (the default), `true` or `false`.
pub(crate) fn push_run_branch_setting(top: &Path) -> Result<PushRunBranch, Refusal> {
    let Some(fields) = publication_fields(top, PUSH_RUN_BRANCH_KEY, PUSH_RUN_BRANCH_VALUES)? else {
        return Ok(PushRunBranch::Cloud);
    };
    match fields.get("pushRunBranch") {
        None => Ok(PushRunBranch::Cloud),
        Some(serde_json::Value::Bool(true)) => Ok(PushRunBranch::Always),
        Some(serde_json::Value::Bool(false)) => Ok(PushRunBranch::Never),
        Some(serde_json::Value::String(word)) if word == "cloud" => Ok(PushRunBranch::Cloud),
        Some(_) => Err(config_error(
            "publication.pushRunBranch must be \"cloud\", true or false.",
            PUSH_RUN_BRANCH_KEY,
            PUSH_RUN_BRANCH_VALUES,
        )),
    }
}

/// The notice of a run branch push that an update merge on origin defers (contract §9.1,
/// "Update merges").
pub(crate) const UPDATE_MERGE_NOTICE: &str = "Origin's run branch holds an update from the default branch, so ADLC pushed nothing. Review checks only the branch's own change. ADLC adds the update when the run closes. Do not pull or merge the default branch into the run branch.";

/// After a `done` reply: push the run branch when the setting and the session allow it and HEAD
/// moved since the last push by more than run data. The push never changes the step's result. Its outcome goes into
/// the reply's `branchPush` only when ADLC tried to push.
pub(crate) fn push_branch_after_done(
    repo: &Repo,
    st: &mut RunState,
    reply: &mut serde_json::Value,
    cloud_session: bool,
    before_push: &mut dyn FnMut(),
) {
    // Local checks first: a run without origin, off its branch, or with nothing new reads no
    // setting and adds no field.
    let Some(branch) = st.branch.clone() else {
        return;
    };
    if repo.branch.as_deref() != Some(branch.as_str()) || !has_origin(repo).unwrap_or(false) {
        return;
    }
    // The read phase's ref batch answers when it can; otherwise git runs.
    let head = match adlc_evidence::batched_rev(&repo.top, "HEAD") {
        Some(head) => head,
        None => match git::git(&repo.top, &["rev-parse", "--verify", "HEAD"]) {
            Ok(head) => head,
            Err(_) => return,
        },
    };
    let head = head.trim().to_string();
    if st.branch_pushed.as_deref() == Some(head.as_str()) {
        return;
    }
    let setting = match push_run_branch_setting(&repo.top) {
        Ok(setting) => setting,
        Err(refusal) => {
            reply["branchPush"] = serde_json::json!({
                "ok": false,
                "message": refusal.message,
                "next": refusal.next,
            });
            return;
        }
    };
    let wanted = match setting {
        PushRunBranch::Always => true,
        PushRunBranch::Never => false,
        PushRunBranch::Cloud => cloud_session,
    };
    if !wanted {
        return;
    }
    // A head that adds only run data to the last pushed head would start CI again on code that
    // did not change. The next `done` that changes other paths pushes these commits too.
    if adlc_evidence::only_run_data_since_push(
        &repo.top,
        &branch,
        &head,
        &st.run,
        st.branch_pushed.as_deref(),
    )
    .unwrap_or(false)
    {
        return;
    }
    before_push();
    match adlc_evidence::push_run_branch(&repo.top, &branch, &head) {
        Ok(pushed) => {
            st.branch_pushed = Some(head.clone());
            match pushed {
                adlc_evidence::RunBranchPush::Current => {}
                adlc_evidence::RunBranchPush::Pushed => {
                    reply["branchPush"] = serde_json::json!({"ok": true, "head": head});
                }
                adlc_evidence::RunBranchPush::UpdateMerge => {
                    reply["branchPush"] = serde_json::json!({
                        "ok": true,
                        "deferred": "update-merge",
                        "head": head,
                        "notice": UPDATE_MERGE_NOTICE,
                    });
                }
            }
        }
        Err(error) => {
            reply["branchPush"] = serde_json::json!({
                "ok": false,
                "message": error.message,
                "next": error.next,
            });
        }
    }
}

/// Refuses `start` before planning when origin refuses pushes to `refs/adlc/*`
/// and, where the config allows it, to the branch mirror `refs/heads/adlc/*`.
/// An origin that git cannot read does not block `start`; the first push that
/// needs it reports the error. `start` never runs SSH for the probe.
///
/// When only the branch mirror is accepted, the run's namespace becomes
/// [`adlc_evidence::Namespace::Branches`], and the second value is the notice.
///
/// The probe's `ls-remote` also reads `branch`, a full ref name on origin. The
/// first value holds the object IDs that origin reports for it, or `None` when
/// the probe did not read origin.
pub(crate) fn probe(
    repo: &Repo,
    st: &mut RunState,
    branch: Option<&str>,
) -> Result<(Option<Vec<String>>, Option<String>), Refusal> {
    use adlc_evidence::PublicationProbe;
    let mirror = branch_mirror_allowed(&repo.top)?;
    match adlc_evidence::probe_publication_cache(&repo.top, false, mirror, branch, true)
        .map_err(failure)?
    {
        (PublicationProbe::Refused(error), _) => {
            let next = if mirror {
                error.next
            } else {
                format!(
                    "{} Or allow the branch mirror refs/heads/adlc/*: remove {BRANCH_MIRROR_KEY} from .adlc/config.json or set it to true.",
                    error.next
                )
            };
            Err(Refusal::new("publication-refused", error.message, next).for_owner())
        }
        (PublicationProbe::Mirror(error, left), tips) => {
            if st.publication != adlc_evidence::Namespace::Branches && !st.published_refs.is_empty()
            {
                // A run never changes its namespace once it published.
                return Err(
                    Refusal::new("publication-refused", error.message, error.next).for_owner(),
                );
            }
            if let Some(branch) = st.branch.as_deref()
                && adlc_evidence::mirror_clash(branch)
            {
                return Err(Refusal::new(
                    "publication-refused",
                    format!(
                        "The run branch `{branch}` clashes with the branch mirror refs/heads/adlc/*, where this run must publish its evidence."
                    ),
                    "Rename the branch with `git branch -m <new name>`, then start again.",
                )
                .for_owner());
            }
            st.publication = adlc_evidence::Namespace::Branches;
            let notice = match left {
                Some(text) => format!("{} {}", mirror_notice(), kept_probe_line(&text)),
                None => mirror_notice(),
            };
            Ok((Some(tips), Some(notice)))
        }
        (PublicationProbe::Accepted | PublicationProbe::Left(_), tips) => Ok((Some(tips), None)),
        _ => Ok((None, None)),
    }
}

/// The `start` notice for a run that publishes to the branch mirror.
pub(crate) fn mirror_notice() -> String {
    format!(
        "Origin refused refs/adlc/*, so this run publishes its evidence to the branch mirror refs/heads/adlc/* on origin. Keep adlc/** out of push-triggered workflows. To refuse instead, set {BRANCH_MIRROR_KEY} to false in .adlc/config.json."
    )
}

/// The one `start` notice line for a mirror probe branch that origin kept.
pub(crate) fn kept_probe_line(text: &str) -> String {
    match adlc_evidence::kept_probe_ref(text) {
        Some(name) => format!(
            "Origin kept the probe branch {}. It is harmless, and the next probe reuses it.",
            name.strip_prefix("refs/heads/").unwrap_or(name)
        ),
        None => text.to_owned(),
    }
}

/// The first line of `init` and doctor when origin refused the probe push.
/// Other probe results give no line: `start` goes on for them.
/// `mirror` says whether the config allows the branch mirror.
pub(crate) fn cannot_hold_run_line(
    probe: &adlc_evidence::PublicationProbe,
    mirror: bool,
) -> Option<String> {
    let adlc_evidence::PublicationProbe::Refused(error) = probe else {
        return None;
    };
    let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    let off = if mirror {
        String::new()
    } else {
        format!(
            " Or allow the branch mirror refs/heads/adlc/*: remove {BRANCH_MIRROR_KEY} from .adlc/config.json or set it to true."
        )
    };
    Some(format!(
        "remote: missing: this remote cannot hold a run. {} So adlc-next start refuses here with publication-refused. Fix: {}{off}",
        one_line(&error.message),
        one_line(&error.next)
    ))
}

pub(crate) fn publish_plan(repo: &Repo, st: &RunState, head: &str) -> Result<String, Refusal> {
    let branch = st.branch.as_deref().ok_or_else(|| {
        Refusal::new(
            "publication",
            "The run has no branch.",
            "Check out a named branch.",
        )
    })?;
    adlc_evidence::publish_plan_branch(&repo.top, branch, head).map_err(failure)
}

pub(crate) fn has_origin(repo: &Repo) -> Result<bool, Refusal> {
    Ok(
        adlc_evidence::reuse_remotes(&repo.top, || git::git(&repo.top, &["remote"]))?
            .iter()
            .any(|remote| remote == "origin"),
    )
}

/// Call only after publication succeeded. A local-only run remains pending so
/// adding origin later cannot make an unchecked step silently skip its refs.
pub(crate) fn remember(repo: &Repo, st: &mut RunState) -> Result<(), Refusal> {
    if has_origin(repo)? {
        st.published_refs = adlc_evidence::local_refs(&repo.top, &st.run).map_err(failure)?;
    }
    Ok(())
}
