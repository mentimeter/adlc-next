//! Tools that a pack's `setup.bins` found under another file name (contract §11, "Tool
//! setup"). The reply of the request names each found file once per run, and the run
//! folder keeps the notices that it gave.
use crate::{git::Repo, state};
use std::collections::BTreeSet;

/// The core-owned file in the run folder that holds the notices already given.
pub(crate) const FILE: &str = "tool-bins.json";

/// The notice for the tools that the checks of this request found through `setup.bins`
/// and that the open run of `repo` did not name yet. Without an open run, it names every
/// found tool.
pub(crate) fn take_notice(repo: &Repo) -> Option<String> {
    let found = adlc_packs::take_bin_notices();
    if found.is_empty() {
        return None;
    }
    let Some(dir) = repo
        .branch
        .as_deref()
        .and_then(|branch| state::find_run(&repo.common_dir, branch))
        .filter(|run| run.status == state::RunStatus::Open)
        .map(|run| state::run_dir(&repo.common_dir, &run.run))
    else {
        return Some(found.join(" "));
    };
    let mut given: BTreeSet<String> = std::fs::read(dir.join(FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let new: Vec<&str> = found
        .iter()
        .filter(|notice| !given.contains(*notice))
        .map(String::as_str)
        .collect();
    if new.is_empty() {
        return None;
    }
    let notice = new.join(" ");
    given.extend(found.iter().cloned());
    let bytes = serde_json::to_vec_pretty(&given).expect("notices are plain JSON");
    // A failed write only names the tool again in a later reply.
    let _ = std::fs::write(dir.join(FILE), bytes);
    Some(notice)
}
