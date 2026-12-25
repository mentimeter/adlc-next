//! First-time notices in the `build` packet for the main agent (contract §6, "The build
//! packet" and §11.1, "Broad tests in CI"). The main agent relays each line to the owner. It
//! is not a question. A file in the run folder keeps the notices already shown.
use crate::git::Repo;
use crate::state::{RunState, RunStatus, WaitingFor};
use crate::steps::CheckCtx;
use std::collections::BTreeSet;

/// The core-owned file in the run folder that holds the notices already shown.
pub(crate) const FILE: &str = "build-notices.json";

const WHOLE_SUITE: &str = "whole-suite";
const OUTSIDE_FAILURE: &str = "outside-failure";

fn saved(dir: &std::path::Path) -> BTreeSet<String> {
    std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn backticked(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("`{name}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Adds the build notice for a packet, once per notice per run. The first shows the
/// whole-suite test command before the first check; the second shows the first failure
/// outside the change with its base verdict and required CI result.
pub(crate) fn packet_notice(repo: &Repo, ctx: &CheckCtx<'_>, st: &RunState) -> Option<String> {
    if st.eval || st.status != RunStatus::Open || st.waiting_for != WaitingFor::Agent {
        return None;
    }
    let dir = ctx.state_dir;
    let mut given = saved(dir);
    let mut lines = Vec::new();
    if !given.contains(WHOLE_SUITE)
        && let Ok(pack) = crate::build_steps::checked_pack_context(ctx)
        && let Some(notice) = adlc_packs::steps::whole_suite_build_notice(&pack)
    {
        lines.push(notice);
        given.insert(WHOLE_SUITE.into());
    }
    if !given.contains(OUTSIDE_FAILURE) {
        let tree = adlc_evidence::subject(&repo.top, "HEAD", None)
            .ok()
            .map(|subject| subject.git_tree);
        if let Some(tree) = tree.as_deref()
            && let Some(failure) = adlc_packs::test_failure::last(dir, tree)
            && failure.only_untouched()
        {
            let mut names = failure.untouched.clone();
            names.extend(failure.tests.untouched.iter().cloned());
            if !names.is_empty() {
                let (verdict, reason) = adlc_packs::base_failures::verdict_at(dir, tree)
                    .unwrap_or(("no-verdict".into(), None));
                let reason = reason
                    .map(|reason| format!(" ({reason})"))
                    .unwrap_or_default();
                let ci = crate::base_tests::ci_result_text(dir, &failure.tests.untouched)
                    .map(|text| format!(" {text}"))
                    .unwrap_or_default();
                lines.push(format!(
                    "The first `build` check failed in tests outside the change: {}. The base verdict is `{verdict}`{reason}.{ci} Tell the owner now; this is a notice, not a question.",
                    backticked(&names)
                ));
                given.insert(OUTSIDE_FAILURE.into());
            }
        }
    }
    if lines.is_empty() {
        return None;
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&given) {
        // A failed write only shows the notice again in a later packet.
        let _ = std::fs::write(dir.join(FILE), bytes);
    }
    Some(lines.join(" "))
}
