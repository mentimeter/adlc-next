//! Updates from the default branch on origin's run branch (contract §9.3, "The run branch").
//!
//! A person can merge origin's default branch into the run branch on the host, for example
//! with GitHub's "Update branch" button. Origin's branch then holds commits that the local run
//! branch does not. The core accepts origin's tip as an **update** of a local commit when every
//! commit that the tip adds, and that neither the local commit nor origin's default branch
//! holds, is a merge of two parents that git makes cleanly with no edits. Such a tip adds no
//! change of its own. The core never merges it into the local branch while the run is open; it
//! adds it after the certificate with one clean merge commit.

use crate::{Error, git};
use std::path::Path;
use std::process::Stdio;

/// The most commits that an update may add. A longer history is not read as an update.
pub const UPDATE_COMMIT_LIMIT: usize = 200;

/// Whether `tip`, origin's run branch, is an update of `head` from origin's default branch.
/// It reads origin's default branch first. Any object or ref that the clone cannot read makes
/// the answer `false`, so the caller keeps its refusal.
pub fn origin_update(repo: &Path, head: &str, tip: &str) -> Result<bool, Error> {
    let Some(default) = default_tip(repo) else {
        return Ok(false);
    };
    is_update(repo, head, tip, &default)
}

/// Whether `tip` is an update of `head` from `default`, with local objects only.
pub fn is_update(repo: &Path, head: &str, tip: &str, default: &str) -> Result<bool, Error> {
    for oid in [head, tip, default] {
        if !crate::object_id(oid) || !have_commit(repo, oid) {
            return Ok(false);
        }
    }
    if tip == head || ancestor(repo, tip, head)? {
        return Ok(false);
    }
    let added = git::text(
        repo,
        &[
            "rev-list",
            "--parents",
            "--end-of-options",
            tip,
            &format!("^{head}"),
            &format!("^{default}"),
        ],
        &[],
    )?;
    let added: Vec<Vec<&str>> = added
        .lines()
        .map(|line| line.split(' ').collect())
        .collect();
    if added.is_empty() || added.len() > UPDATE_COMMIT_LIMIT {
        return Ok(false);
    }
    for commit in &added {
        let [commit, first, second] = commit.as_slice() else {
            return Ok(false);
        };
        let tree = git::text(repo, &["rev-parse", &format!("{commit}^{{tree}}")], &[])?;
        if clean_merge(repo, first, second)?.as_deref() != Some(tree.as_str()) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Writes the merge commit of `certified` and the update `tip`, first parent `certified`.
/// `None` when the two do not merge cleanly. The commit signs when `certified` is signed or
/// the owner's git signs every commit.
pub fn merge_update(
    repo: &Path,
    certified: &str,
    tip: &str,
    branch: &str,
) -> Result<Option<String>, Error> {
    let Some(tree) = clean_merge(repo, certified, tip)? else {
        return Ok(None);
    };
    let signed = crate::has_signature(repo, certified)? || gpg_sign(repo);
    let message = format!(
        "Merge the update from the default branch into {branch}\n\nOrigin's `{branch}` held an update from the default branch at {tip}. The core adds it after the certificate of {certified}."
    );
    let mut command = crate::git_checkout_command(repo)?;
    command.current_dir(repo).stdin(Stdio::null()).args([
        "commit-tree",
        if signed { "-S" } else { "--no-gpg-sign" },
        "-p",
        certified,
        "-p",
        tip,
        "-m",
        &message,
        &tree,
    ]);
    let out = crate::git_output(&mut command, &[]).map_err(|error| {
        Error::new(
            format!("Cannot run git commit-tree: {error}."),
            "Check that git runs from the trusted PATH, then retry the operation.",
        )
    })?;
    if !out.status.success() {
        let detail = String::from_utf8_lossy(&out.stderr).trim().to_owned();
        return Err(Error::new(
            format!(
                "The core could not write the merge of the update from the default branch: {detail}."
            ),
            if signed {
                "Fix your git signing setup so that `git commit -S` works, then retry the operation."
            } else {
                "Fix the git error above, then retry the operation."
            },
        ));
    }
    let commit = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !crate::object_id(&commit) {
        return Err(Error::new(
            "git commit-tree returned no commit id.",
            "Check the clone's git, then retry the operation.",
        ));
    }
    Ok(Some(commit))
}

/// The tree of a clean merge of `first` and `second`, or `None` when they conflict.
fn clean_merge(repo: &Path, first: &str, second: &str) -> Result<Option<String>, Error> {
    let out = git::output(
        repo,
        &[
            "merge-tree",
            "--write-tree",
            "--no-messages",
            "--end-of-options",
            first,
            second,
        ],
        &[],
    )?;
    match out.status.code() {
        Some(0) => {
            let tree = String::from_utf8_lossy(&out.stdout);
            let tree = tree.lines().next().unwrap_or_default().trim();
            Ok(crate::object_id(tree).then(|| tree.to_owned()))
        }
        Some(1) => Ok(None),
        _ => Err(Error::new(
            format!(
                "git merge-tree failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            "Upgrade git to 2.39 or later, then retry the operation.",
        )),
    }
}

/// Origin's default branch tip, read from origin when the clone can, else from the local
/// tracking ref.
fn default_tip(repo: &Path) -> Option<String> {
    let name =
        crate::origin_head_branch(repo).ok().flatten().or_else(|| {
            match git::default_base(repo).ok()? {
                git::DefaultBase::Found(reference) => {
                    git::text(repo, &["rev-parse", "--symbolic-full-name", reference], &[])
                        .ok()?
                        .strip_prefix("refs/remotes/origin/")
                        .map(str::to_owned)
                }
                _ => None,
            }
        })?;
    crate::fetch_branch_tip(repo, &name).or_else(|| {
        git::resolve(repo, &format!("refs/remotes/origin/{name}^{{commit}}"))
            .ok()
            .flatten()
    })
}

fn have_commit(repo: &Path, oid: &str) -> bool {
    git::resolve(repo, &format!("{oid}^{{commit}}"))
        .ok()
        .flatten()
        .is_some()
}

fn ancestor(repo: &Path, older: &str, newer: &str) -> Result<bool, Error> {
    let out = git::output(
        repo,
        &[
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            older,
            newer,
        ],
        &[],
    )?;
    Ok(out.status.success())
}

fn gpg_sign(repo: &Path) -> bool {
    git::output(repo, &["config", "--bool", "commit.gpgSign"], &[])
        .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).trim() == "true")
}
