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
    adlc_evidence::publish_to(&repo.top, &st.run, st.publication).map_err(failure)?;
    remember(repo, st)
}

/// The config key that turns the branch mirror off.
pub(crate) const BRANCH_MIRROR_KEY: &str = "publication.branchMirror";

/// Whether the repository allows the branch mirror: `publication.branchMirror`
/// in the working tree's `.adlc/config.json`. Absent means allowed.
pub(crate) fn branch_mirror_allowed(top: &Path) -> Result<bool, Refusal> {
    let bad = |what: &str| {
        Refusal::new(
            "config",
            format!(".adlc/config.json: {what}"),
            format!(
                "Set {BRANCH_MIRROR_KEY} to true or false, or remove it, in .adlc/config.json. Then retry."
            ),
        )
        .for_owner()
    };
    let text = match std::fs::read_to_string(top.join(".adlc/config.json")) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(bad(&format!("cannot read the file: {error}."))),
    };
    let value: serde_json::Value =
        serde_json::from_str(&text).map_err(|error| bad(&format!("invalid JSON: {error}.")))?;
    let Some(publication) = value.get("publication") else {
        return Ok(true);
    };
    let Some(fields) = publication.as_object() else {
        return Err(bad("publication must be an object."));
    };
    if let Some(key) = fields.keys().find(|key| *key != "branchMirror") {
        return Err(bad(&format!(
            "publication.{key} is not a setting; publication holds only branchMirror."
        )));
    }
    match fields.get("branchMirror") {
        None => Ok(true),
        Some(serde_json::Value::Bool(allowed)) => Ok(*allowed),
        Some(_) => Err(bad("publication.branchMirror must be true or false.")),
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
                && (branch == "adlc" || branch.starts_with("adlc/"))
            {
                return Err(Refusal::new(
                    "publication-refused",
                    format!(
                        "The run branch `{branch}` is inside the branch mirror refs/heads/adlc/*, where this run must publish its evidence."
                    ),
                    "Rename the branch outside adlc/, for example with `git branch -m <new name>`, then start again.",
                )
                .for_owner());
            }
            st.publication = adlc_evidence::Namespace::Branches;
            let notice = match left {
                Some(text) => format!("{} {text}", mirror_notice()),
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
        "Origin refused refs/adlc/*, so this run publishes its evidence to the branch mirror refs/heads/adlc/* on origin. Keep adlc/** out of push-triggered workflows. To refuse instead, set {BRANCH_MIRROR_KEY} to false in .adlc/config.json. This key steers only the core; the gate reads either name."
    )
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
    Ok(git::git(&repo.top, &["remote"])?
        .lines()
        .any(|remote| remote == "origin"))
}

/// Call only after publication succeeded. A local-only run remains pending so
/// adding origin later cannot make an unchecked step silently skip its refs.
pub(crate) fn remember(repo: &Repo, st: &mut RunState) -> Result<(), Refusal> {
    if has_origin(repo)? {
        st.published_refs = adlc_evidence::local_refs(&repo.top, &st.run).map_err(failure)?;
    }
    Ok(())
}
