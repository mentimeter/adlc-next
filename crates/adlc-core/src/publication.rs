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

/// Call only after publication succeeded. A local-only run remains pending so
/// adding origin later cannot make an unchecked step silently skip its refs.
pub(crate) fn remember(repo: &Repo, st: &mut RunState) -> Result<(), Refusal> {
    if git::git(&repo.top, &["remote"])?
        .lines()
        .any(|remote| remote == "origin")
    {
        st.published_refs = adlc_evidence::local_refs(&repo.top, &st.run).map_err(failure)?;
    }
    Ok(())
}
