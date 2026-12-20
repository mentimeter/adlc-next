//! Moves the own commits of a run that started on an unmerged parent branch onto origin's
//! default branch, after the parent merged (contract 7.2, "Restack after the parent merged:
//! `restack`").
//!
//! The core fetches the default branch, checks that the parent's change is on it, and runs
//! `git rebase --onto <default tip> <parent tip>`. The run's commits keep their patch id when
//! the rebase has no conflict, so the run's certificate still matches the pull request. The core
//! then pushes the branch and points the pull request at the default branch.

use crate::{
    git::Repo,
    rebase::{commit_of, short, trusted},
    refusal::Refusal,
    state,
};
use adlc_gate::stack::{ParentFacts, RestackOutcome, restack_outcome};
use serde_json::{Value, json};
use std::path::Path;

const CLEAN_NEXT: &str = "Commit or remove the listed changes, then run adlc-next restack again.";

fn refuse(code: &'static str, message: impl Into<String>, next: impl Into<String>) -> Refusal {
    Refusal::new(code, message, next)
}

fn ancestor(top: &Path, ancestor: &str, descendant: &str) -> Result<bool, Refusal> {
    let out = trusted(
        top,
        &["merge-base", "--is-ancestor", ancestor, descendant],
        false,
    )?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(crate::rebase::git_failure(
            "restack-read",
            "merge-base --is-ancestor",
            &out.stderr,
            "Fetch the history of the branch and of origin's default branch, then run adlc-next restack again.",
        )),
    }
}

/// Whether the tree of `to` already holds the parent's change: a merge of the parent's tip into
/// `to` leaves the tree of `to` as it is. This finds a squash merge, which has no shared commit.
fn changes_on(top: &Path, to: &str, tip: &str) -> Result<bool, Refusal> {
    let merged = trusted(top, &["merge-tree", "--write-tree", to, tip], true)?;
    if !merged.status.success() {
        return Ok(false);
    }
    let tree = String::from_utf8_lossy(&merged.stdout)
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let Some(commit) = commit_of(top, to)? else {
        return Ok(false);
    };
    let own = trusted(top, &["rev-parse", &format!("{commit}^{{tree}}")], false)?;
    let own = String::from_utf8_lossy(&own.stdout).trim().to_owned();
    Ok(!tree.is_empty() && own == tree)
}

/// Whether the tree of `to` holds a run folder of `run`.
fn ticket_on(top: &Path, to: &str, run: &str) -> Result<bool, Refusal> {
    let out = trusted(
        top,
        &["ls-tree", "--name-only", to, "--", ".adlc/changes/"],
        false,
    )?;
    let listed = String::from_utf8_lossy(&out.stdout).into_owned();
    let names: Vec<&str> = listed
        .lines()
        .filter_map(|line| line.strip_prefix(".adlc/changes/"))
        .collect();
    Ok(!adlc_evidence::run_folder::matches(run, names).is_empty())
}

/// `adlc-next restack`, in the checkout of the run's branch.
pub fn run(cwd: &Path) -> Result<Value, Refusal> {
    let repo = crate::git::discover(cwd)?;
    restack(&repo)
}

fn restack(repo: &Repo) -> Result<Value, Refusal> {
    let Some(branch) = repo.branch.clone() else {
        return Err(refuse(
            "detached-head",
            "HEAD is detached, so there is no run branch to restack.",
            "Check out the run's branch, then run adlc-next restack again.",
        ));
    };
    let Some(st) = state::find_run(&repo.common_dir, &branch) else {
        return Err(refuse(
            "restack-no-run",
            format!("Branch `{branch}` has no run."),
            "Run adlc-next restack from the checkout of a run's branch.",
        ));
    };
    let dir = state::run_dir(&repo.common_dir, &st.run);
    let signals = crate::signals::load(&dir)?.ok_or_else(|| {
        refuse(
            "restack-no-run",
            format!("Run {} has no recorded base.", st.run),
            "Run adlc-next restack only for a run that started on a parent branch.",
        )
    })?;
    let Some(stack) = signals.stack_base.clone() else {
        return Err(refuse(
            "restack-not-stacked",
            format!(
                "Run {} started on origin's default branch, not on a parent branch.",
                st.run
            ),
            "Nothing to restack. Use rebase or move to take a newer default branch.",
        ));
    };
    let default = match &signals.base_ref {
        Some(base_ref) if crate::publication::has_origin(repo)? => {
            crate::signals::default_branch(&repo.top, base_ref)?
        }
        _ => None,
    };
    let Some((tracking, remote)) = default else {
        return Err(refuse(
            "restack-no-default",
            "The run base does not come from origin's default branch, so there is nothing to restack onto.",
            "Check that origin is set and that refs/remotes/origin/HEAD names its default branch, then run adlc-next restack again.",
        ));
    };
    crate::statements::require_clean(repo, "restack", (CLEAN_NEXT, CLEAN_NEXT))?;
    let head = crate::statements::head(repo)?;
    let to = crate::rebase::fetch(repo, &tracking, &remote)?;
    let default_name = remote.strip_prefix("refs/heads/").unwrap_or(&remote);
    let mut facts = ParentFacts {
        run: signals.stack_parent.is_some(),
        ticket_on_base: match &signals.stack_parent {
            Some(parent) => ticket_on(&repo.top, &to, parent)?,
            None => false,
        },
        tip_on_base: ancestor(&repo.top, &stack.tip, &to)?,
        changes_on_base: changes_on(&repo.top, &to, &stack.tip)?,
        tip_on_head: ancestor(&repo.top, &stack.tip, &head)?,
        conflict: false,
    };
    let mut reply =
        json!({"ok": true, "run": st.run, "parent": stack.branch, "from": stack.tip, "to": to});
    match restack_outcome(&facts) {
        RestackOutcome::UpToDate => {
            reply["restacked"] = json!(false);
            reply["text"] = json!(format!(
                "Branch `{branch}` no longer carries the commits of `{}`. Nothing moved.",
                stack.branch
            ));
            return Ok(reply);
        }
        RestackOutcome::ParentOpen => {
            return Err(refuse(
                "restack-parent-open",
                format!(
                    "The change of the parent branch `{}` is not on {tracking} yet.",
                    stack.branch
                ),
                "Merge the parent pull request first, then run adlc-next restack again.",
            ));
        }
        RestackOutcome::NewRound | RestackOutcome::Restacked => {}
    }
    let rebased = trusted(
        &repo.top,
        &["rebase", "--quiet", "--onto", &to, &stack.tip, &branch],
        true,
    )?;
    if !rebased.status.success() {
        let _ = trusted(&repo.top, &["rebase", "--abort"], true);
        facts.conflict = true;
    }
    if restack_outcome(&facts) == RestackOutcome::NewRound {
        return Err(refuse(
            "restack-conflict",
            format!(
                "The run's own commits conflict with {tracking} at {}. The branch stays as it was.",
                short(&to)
            ),
            "A changed patch cannot keep the run's certificate. Ask the owner to stop this run with the `confirm` action, kind `stop`, then start a new run for the change on the default branch.",
        ));
    }
    let new_head = crate::statements::head(repo)?;
    reply["restacked"] = json!(true);
    reply["head"] = json!(new_head);
    // The pushed branch moves to the restacked commits. The lease refuses when origin's branch
    // moved since the core read it.
    let pushed = trusted(
        &repo.top,
        &[
            "push",
            "--quiet",
            &format!("--force-with-lease=refs/heads/{branch}:{head}"),
            "origin",
            &format!("{new_head}:refs/heads/{branch}"),
        ],
        true,
    );
    let mut notes = Vec::new();
    match pushed {
        Ok(out) if out.status.success() => reply["pushed"] = json!(true),
        _ => {
            reply["pushed"] = json!(false);
            notes.push(format!(
                "The core could not push the branch: run `git push --force-with-lease origin {branch}`."
            ));
        }
    }
    let retargeted = crate::pull_request_step::GitHubPullRequests::for_early_draft(&repo.top)
        .and_then(|host| {
            let pull = host.find_plan_pull(&branch, None)?;
            match pull {
                Some(pull) => host
                    .retarget(pull.number, default_name)
                    .map(|_| Some(pull.number)),
                None => Ok(None),
            }
        });
    match retargeted {
        Ok(Some(number)) => reply["pullRequest"] = json!(number),
        Ok(None) => {}
        Err(_) => notes.push(format!(
            "The core could not point the pull request at `{default_name}`: run `gh pr edit --base {default_name}`."
        )),
    }
    let _ = state::append_log(
        &dir,
        &json!({"ts": crate::engine::now_millis(), "event": "restack", "from": stack.tip, "to": to, "parent": stack.branch}),
    );
    let mut text = format!(
        "Moved the run's own commits from `{}` onto {tracking} at {}. The patch did not change, so the certificate still holds.",
        stack.branch,
        short(&to)
    );
    for note in notes {
        text.push(' ');
        text.push_str(&note);
    }
    reply["text"] = json!(text);
    Ok(reply)
}
