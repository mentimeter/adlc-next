//! Update merges: a merge of origin's default branch into a run branch, such as the one that
//! GitHub's **Update branch** button writes (contract §9.1, "Update merges").
use crate::{Error, git};
use std::path::Path;

/// How deep the second parent of an update merge may itself be an update merge. ADLC's own
/// close-time merge has an update merge as its second parent; a person can repeat the button.
const NESTED_LIMIT: usize = 8;

/// Whether `merge` is an update merge for a branch whose history `head` holds, with
/// `default_tip` the tip of origin's default branch. Every object must be local.
///
/// It holds only when all of these hold:
///
/// - `merge` has exactly two parents;
/// - the first parent is in `head`'s history;
/// - the second parent is in `default_tip`'s history, or is itself an update merge;
/// - `merge`'s tree is the clean result of `git merge-tree --write-tree` of its parents, so
///   nobody edited the merge by hand.
///
/// A clone that configures a merge driver never has an update merge: `merge-tree` would run
/// that program from clone config.
pub fn is_update_merge(
    repo: &Path,
    merge: &str,
    head: &str,
    default_tip: &str,
) -> Result<bool, Error> {
    if merge_drivers(repo)? {
        return Ok(false);
    }
    check(repo, merge, head, default_tip, 0)
}

fn check(
    repo: &Path,
    merge: &str,
    head: &str,
    default_tip: &str,
    depth: usize,
) -> Result<bool, Error> {
    let Some((first, second)) = two_parents(repo, merge)? else {
        return Ok(false);
    };
    let from_head = is_ancestor(repo, &first, head)?
        || (depth < NESTED_LIMIT && check(repo, &first, head, default_tip, depth + 1)?);
    if !from_head {
        return Ok(false);
    }
    let from_default = is_ancestor(repo, &second, default_tip)?
        || (depth < NESTED_LIMIT && check(repo, &second, head, default_tip, depth + 1)?);
    if !from_default {
        return Ok(false);
    }
    let tree = git::text(
        repo,
        &["rev-parse", "--verify", &format!("{merge}^{{tree}}")],
        &[],
    )?;
    Ok(clean_merge(repo, &first, &second)?.as_deref() == Some(tree.as_str()))
}

/// The two parents of `commit`, or `None` when it has another number of parents.
pub(crate) fn two_parents(repo: &Path, commit: &str) -> Result<Option<(String, String)>, Error> {
    let line = git::text(
        repo,
        &[
            "rev-list",
            "--parents",
            "-n",
            "1",
            "--end-of-options",
            commit,
        ],
        &[],
    )?;
    let ids: Vec<&str> = line.split_whitespace().collect();
    Ok(match ids.as_slice() {
        [_, first, second] => Some(((*first).to_owned(), (*second).to_owned())),
        _ => None,
    })
}

/// Whether `ancestor` is in the history of `commit`.
pub(crate) fn is_ancestor(repo: &Path, ancestor: &str, commit: &str) -> Result<bool, Error> {
    let out = git::output(
        repo,
        &[
            "merge-base",
            "--is-ancestor",
            "--end-of-options",
            ancestor,
            commit,
        ],
        &[],
    )?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(Error::new(
            format!(
                "Could not check whether `{commit}` contains `{ancestor}`: {}.",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            "Fetch origin's run branch and default branch (unshallow the clone if needed), then retry.",
        )),
    }
}

/// The tree of a clean merge of `ours` and `theirs`, or `None` when the merge conflicts.
/// With `base`, the merge uses it as the merge base. A git without `merge-tree --write-tree`
/// (before 2.38) refuses with a next action.
pub(crate) fn clean_merge(repo: &Path, ours: &str, theirs: &str) -> Result<Option<String>, Error> {
    merge_tree(repo, None, ours, theirs)
}

/// [`clean_merge`] with an explicit merge base.
pub fn clean_merge_with_base(
    repo: &Path,
    base: &str,
    ours: &str,
    theirs: &str,
) -> Result<Option<String>, Error> {
    if merge_drivers(repo)? {
        return Ok(None);
    }
    merge_tree(repo, Some(base), ours, theirs)
}

fn merge_tree(
    repo: &Path,
    base: Option<&str>,
    ours: &str,
    theirs: &str,
) -> Result<Option<String>, Error> {
    let base_arg = base.map(|base| format!("--merge-base={base}"));
    let mut args = vec!["merge-tree", "--write-tree", "--no-messages"];
    args.extend(base_arg.as_deref());
    args.extend(["--end-of-options", ours, theirs]);
    let out = git::output(repo, &args, &[])?;
    match out.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .map(str::to_owned)
            .filter(|tree| crate::object_id(tree))),
        Some(1) => Ok(None),
        _ => Err(Error::new(
            format!(
                "git merge-tree failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            "Upgrade git to 2.38 or later, then retry.",
        )),
    }
}

/// Whether clone config names a merge driver, a program that `merge-tree` would run.
pub(crate) fn merge_drivers(repo: &Path) -> Result<bool, Error> {
    let out = git::output(
        repo,
        &[
            "config",
            "--includes",
            "--name-only",
            "--get-regexp",
            r"^merge\..*\.driver$",
        ],
        &[],
    )?;
    Ok(out.status.code() != Some(1))
}
