//! A branch is merged when merging its committed work adds nothing to the default tip.
use super::local;
use crate::git::Repo;
use std::time::Instant;

pub(crate) struct Merged {
    pub branch: String,
    pub tip: String,
    pub tracking_is_current: bool,
}

pub(crate) fn merged(repo: &Repo, head: &str) -> Option<Merged> {
    let top = &repo.top;
    let branch = crate::worktree::default_branch(top)?;
    let local_tip = local::read(
        top,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/remotes/origin/{branch}^{{commit}}"),
        ],
    )
    .ok()?;

    // `merge-tree` can run a configured merge driver. Leave those checkouts on
    // the existing-work path rather than executing a program from clone config.
    let drivers = local::output(
        top,
        &[
            "config",
            "--includes",
            "--name-only",
            "--get-regexp",
            r"^merge\..*\.driver$",
        ],
    )
    .ok()?;
    if drivers.status.code() != Some(1) {
        return None;
    }

    let tip = adlc_evidence::with_git_deadline(
        Some(Instant::now() + crate::worktree::FETCH_LIMIT),
        || adlc_evidence::fetch_branch_tip(top, &branch),
    )
    .unwrap_or_else(|| local_tip.clone());
    let tree = local::read(top, &["rev-parse", "--verify", &format!("{tip}^{{tree}}")]).ok()?;
    let mut command = adlc_evidence::GitReader::open(top).ok()?.command();
    let output = adlc_evidence::git_output_limited(
        command.args(["merge-tree", "--write-tree", &tip, head]),
        &[],
        64 * 1024,
    )
    .ok()?;
    let merged_tree = std::str::from_utf8(&output.stdout).ok()?.trim_end();
    (output.status.success() && merged_tree == tree).then(|| Merged {
        branch,
        tracking_is_current: tip == local_tip,
        tip,
    })
}
