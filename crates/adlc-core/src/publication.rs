//! Keep pending publication durable across unchecked steps and retries.
use crate::{
    git::{self, Repo},
    refusal::Refusal,
    state::RunState,
};

fn failure(error: adlc_evidence::Error) -> Refusal {
    Refusal::new("evidence", error.message, error.next)
}

pub(crate) fn publish(repo: &Repo, st: &mut RunState) -> Result<(), Refusal> {
    adlc_evidence::publish(&repo.top, &st.run).map_err(failure)?;
    remember(repo, st)
}

/// Refuses `start` before planning when origin refuses pushes to `refs/adlc/*`.
/// An origin that git cannot read does not block `start`; the first push that
/// needs it reports the error. `start` never runs SSH for the probe.
///
/// The probe's `ls-remote` also reads `branch`, a full ref name on origin. The
/// result holds the object IDs that origin reports for it, or `None` when the
/// probe did not read origin.
pub(crate) fn probe(repo: &Repo, branch: Option<&str>) -> Result<Option<Vec<String>>, Refusal> {
    use adlc_evidence::PublicationProbe;
    match adlc_evidence::probe_publication_reading(&repo.top, false, branch).map_err(failure)? {
        (PublicationProbe::Refused(error), _) => {
            Err(Refusal::new("publication-refused", error.message, error.next).for_owner())
        }
        (PublicationProbe::Accepted | PublicationProbe::Left(_), tips) => Ok(Some(tips)),
        _ => Ok(None),
    }
}

/// The first line of `init` and doctor when origin refused the probe push.
/// Other probe results give no line: `start` goes on for them.
pub(crate) fn cannot_hold_run_line(probe: &adlc_evidence::PublicationProbe) -> Option<String> {
    let adlc_evidence::PublicationProbe::Refused(error) = probe else {
        return None;
    };
    let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(format!(
        "remote: missing: this remote cannot hold a run. {} So adlc-next start refuses here with publication-refused. Fix: {}",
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
