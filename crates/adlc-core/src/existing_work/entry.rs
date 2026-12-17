use crate::refusal::Refusal;
use serde::Deserialize;

/// The next action for uncommitted changes at `start`, with or without a request.
pub const DIRTY_NEXT: &str = "These changes are not committed, so a run cannot start. Ask the owner to choose how to handle each change. The owner can commit changes, or preserve them elsewhere and restore tracked files or move untracked files out of the checkout. Ignored files may need to be unignored or deliberately force-added before committing. The owner can relocate nested repositories safely outside the checkout; `git stash` does not save nested repositories. Do not move, delete or revert these files yourself. Then call start again.";
/// The next action at `start` when index flags hide tracked paths.
pub const DIRTY_HIDDEN_NEXT: &str = "Run git update-index --no-skip-worktree / --no-assume-unchanged on them. Then ask the owner to choose how to handle each change. The owner can commit changes, or preserve them elsewhere and restore tracked files or move untracked files out of the checkout. Ignored files may need to be unignored or deliberately force-added before committing. The owner can relocate nested repositories safely outside the checkout; `git stash` does not save nested repositories. Do not move, delete or revert these files yourself. Then call start again.";

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Facts {
    pub detached: bool,
    pub open_run: bool,
    pub dirty: bool,
    #[serde(default)]
    pub unborn_head: bool,
    pub origin_head: bool,
    /// Present only when the current branch is origin's default branch.
    #[serde(default)]
    pub default_branch: Option<String>,
    pub merge_base_count: usize,
    pub commits_ahead: usize,
    pub patch_id: bool,
    /// The net diff from the merge-base holds only what `init` writes.
    #[serde(default)]
    pub setup_only: bool,
    #[serde(default)]
    pub stopped_run: Option<String>,
    /// The folder of `stopped_run` under `.adlc/changes/`. Absent means the run id.
    #[serde(default)]
    pub stopped_folder: Option<String>,
    pub other_ticket: bool,
    /// A readable branch name for the commits ahead, from the newest commit's subject, such as
    /// `abc-12-export-rows`. Absent means the hint shows `<name>`.
    #[serde(default)]
    pub branch_name: Option<String>,
}

pub fn decide(facts: &Facts) -> Result<(), Refusal> {
    let (code, message, next) = if facts.detached {
        (
            "detached-head",
            "HEAD is detached, so a run has no branch to belong to.",
            "Check out a branch, then call start again.",
        )
    } else if facts.open_run {
        (
            "run-open",
            "This branch already has an open run.",
            "Call next to resume the open run.",
        )
    } else if facts.dirty {
        (
            "uncommitted-changes",
            "The working tree has uncommitted changes.",
            DIRTY_NEXT,
        )
    } else if facts.unborn_head {
        (
            "no-existing-work",
            "There is nothing to check: no commits ahead with a change outside run data.",
            "Make and commit a change, or call start with a request for new work.",
        )
    } else if !facts.origin_head {
        (
            "existing-work-no-base",
            "Origin's default branch is not recorded locally.",
            "Run `git remote set-head origin --auto`, then call start again.",
        )
    } else if facts.merge_base_count == 0 {
        (
            "existing-work-no-base",
            "The branch has no merge-base with origin's default branch.",
            "Run `git fetch --unshallow origin`, then call start again.",
        )
    } else if facts.merge_base_count > 1 {
        (
            "existing-work-many-bases",
            "The branch has more than one merge-base with origin's default branch.",
            "Merge or rebase onto the default branch, then call start again.",
        )
    } else if facts.commits_ahead == 0 || !facts.patch_id {
        (
            "no-existing-work",
            "There is nothing to check: no commits ahead with a change outside run data.",
            "Make and commit a change, or call start with a request for new work.",
        )
    } else if facts.setup_only {
        (
            "no-existing-work",
            "There is nothing to check: the commits ahead change only setup files.",
            "Make and commit a change, or call start with a request for new work.",
        )
    } else if let Some(branch) = &facts.default_branch {
        return Err(Refusal::new(
            "existing-work-on-default-branch",
            format!(
                "These commits are on `{branch}`, origin's default branch, so a run cannot publish them."
            ),
            format!(
                "Move them to a branch with `git switch -c {}`, then call start again.",
                facts.branch_name.as_deref().unwrap_or("<name>")
            ),
        ));
    } else if let Some(id) = &facts.stopped_run {
        return Err(crate::restart::refusal(
            id,
            facts.stopped_folder.as_deref().unwrap_or(id),
        ));
    } else if facts.other_ticket {
        (
            "existing-work-has-ticket",
            "The diff already holds a ticket.json; a pull request can hold only one run.",
            "Resume that run or remove its folder in a commit, then call start again.",
        )
    } else {
        return Ok(());
    };
    Err(Refusal::new(code, message, next))
}
