//! Conflict resolutions: a merge of origin's default branch into a certified change, or a
//! rebase of that change onto a newer default-branch commit, that git could not finish on its
//! own (contract §9.1, "Conflict resolutions").
//!
//! The resolution is the difference between what git merged on its own, with conflict
//! markers, and what the author committed. Plain git finds it: `git merge-tree` of the merge's
//! parents, or of the certified change replayed onto the new base.
use crate::{Error, git, update_merge};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// How the author brought the certified change onto the newer base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A merge commit whose second parent comes from origin's default branch.
    Merge,
    /// The certified change rewritten onto a newer default-branch commit.
    Rebase,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
        }
    }
}

/// What the resolution changed, from the cheapest to check to the one that is not a
/// resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    /// Each conflicted hunk takes one side verbatim, or both sides in either order, and every
    /// other file equals git's merge. The certificate carries with no new check.
    Mechanical,
    /// The resolution wrote new lines in a conflicted file. A resolution round checks only
    /// those lines.
    Edited,
    /// The resolution also changed a file without a conflict. That is new work, not a
    /// resolution: it is not carried and takes no resolution round.
    Outside,
}

impl Tier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mechanical => "mechanical",
            Self::Edited => "edited",
            Self::Outside => "outside",
        }
    }
}

/// A conflict resolution of a certified change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// The commit that holds the resolution: the merge, or the rebased head.
    pub commit: String,
    pub kind: Kind,
    pub tier: Tier,
    /// The tree that git wrote on its own, with conflict markers in each conflicted file.
    pub merged: String,
    /// The conflicted paths, sorted.
    pub conflicted: Vec<String>,
    /// The paths without a conflict that differ from git's merge, sorted.
    pub outside: Vec<String>,
    /// `sha256:<hex>` of the resolution diff: `git diff` from [`Resolution::merged`] to the
    /// commit's tree, with full object ids and binary data.
    pub diff: String,
    /// For each changed text path, the line numbers in the commit's tree that the resolution
    /// added, sorted.
    pub added: BTreeMap<String, Vec<usize>>,
}

/// The conflict resolution that `head` holds for the certified commit `certified`, with
/// `default_tip` the tip of origin's default branch. `None` when `head` holds none:
///
/// - for a merge, `head` has two parents, the first holds `certified` through update merges
///   only, the second is in `default_tip`'s history, and git's merge of the two conflicts;
/// - for a rebase, `head` does not hold `certified`, has no merge past its merge base with
///   `default_tip`, and the replay of the certified change onto that merge base conflicts.
///
/// A clean merge or replay is no resolution: the update merge and patch id rules cover it. A
/// clone that configures a merge driver has none, as for update merges. Every object must be
/// local.
pub fn find(
    repo: &Path,
    certified: &str,
    head: &str,
    default_tip: &str,
) -> Result<Option<Resolution>, Error> {
    if update_merge::merge_drivers(repo)? {
        return Ok(None);
    }
    let Some(certified) = commit(repo, certified)? else {
        return Ok(None);
    };
    let Some(head) = commit(repo, head)? else {
        return Ok(None);
    };
    let Some(tip) = commit(repo, default_tip)? else {
        return Ok(None);
    };
    if certified == head {
        return Ok(None);
    }
    let old_base = merge_base(repo, &certified, &tip)?;
    if update_merge::is_ancestor(repo, &certified, &head)? {
        let Some((first, second)) = update_merge::two_parents(repo, &head)? else {
            return Ok(None);
        };
        if !update_merge::is_ancestor(repo, &certified, &first)?
            || !update_merge::is_ancestor(repo, &second, &tip)?
            || !only_update_merges(repo, &certified, &first, &tip)?
        {
            return Ok(None);
        }
        let Some((merged, conflicted)) = conflicted_merge(repo, None, &first, &second)? else {
            return Ok(None);
        };
        let sides = Sides {
            ours: &first,
            theirs: &second,
        };
        classify(repo, &head, Kind::Merge, merged, conflicted, sides).map(Some)
    } else {
        let new_base = merge_base(repo, &head, &tip)?;
        if new_base == old_base
            || !update_merge::is_ancestor(repo, &old_base, &new_base)?
            || !git::text(
                repo,
                &["rev-list", "--merges", &format!("{new_base}..{head}"), "--"],
                &[],
            )?
            .is_empty()
        {
            return Ok(None);
        }
        let Some((merged, conflicted)) =
            conflicted_merge(repo, Some(&old_base), &new_base, &certified)?
        else {
            return Ok(None);
        };
        let sides = Sides {
            ours: &new_base,
            theirs: &certified,
        };
        classify(repo, &head, Kind::Rebase, merged, conflicted, sides).map(Some)
    }
}

/// The two commits whose versions a conflicted hunk may take.
struct Sides<'a> {
    ours: &'a str,
    theirs: &'a str,
}

fn commit(repo: &Path, reference: &str) -> Result<Option<String>, Error> {
    git::resolve(repo, &format!("{reference}^{{commit}}"))
}

fn merge_base(repo: &Path, one: &str, other: &str) -> Result<String, Error> {
    git::text(repo, &["merge-base", "--end-of-options", one, other], &[])
}

/// Whether every commit in `certified..first` that `tip` does not hold is an update merge.
fn only_update_merges(repo: &Path, certified: &str, first: &str, tip: &str) -> Result<bool, Error> {
    if certified == first {
        return Ok(true);
    }
    let list = git::text(
        repo,
        &[
            "rev-list",
            &format!("{certified}..{first}"),
            &format!("^{tip}"),
            "--",
        ],
        &[],
    )?;
    for commit in list.lines() {
        if !update_merge::is_update_merge(repo, commit, first, tip)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Git's merge of `ours` and `theirs`, with `base` as merge base when given: the tree with
/// conflict markers and the conflicted paths. `None` when the merge is clean.
fn conflicted_merge(
    repo: &Path,
    base: Option<&str>,
    ours: &str,
    theirs: &str,
) -> Result<Option<(String, Vec<String>)>, Error> {
    let base_arg = base.map(|base| format!("--merge-base={base}"));
    let mut args = vec![
        "-c",
        "merge.conflictStyle=merge",
        "merge-tree",
        "--write-tree",
        "-z",
        "--name-only",
        "--no-messages",
    ];
    args.extend(base_arg.as_deref());
    args.extend(["--end-of-options", ours, theirs]);
    let out = git::output(repo, &args, &[])?;
    match out.status.code() {
        Some(0) => Ok(None),
        Some(1) => {
            let mut fields = out.stdout.split(|b| *b == 0).filter(|f| !f.is_empty());
            let tree = fields
                .next()
                .map(|tree| String::from_utf8_lossy(tree).into_owned())
                .filter(|tree| crate::object_id(tree))
                .ok_or_else(|| {
                    Error::new(
                        "git merge-tree wrote no tree for a conflicted merge.",
                        "Upgrade git to 2.38 or later, then retry.",
                    )
                })?;
            let conflicted: BTreeSet<String> = fields
                .map(|path| String::from_utf8_lossy(path).into_owned())
                .collect();
            Ok(Some((tree, conflicted.into_iter().collect())))
        }
        _ => Err(Error::new(
            format!(
                "git merge-tree failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ),
            "Upgrade git to 2.38 or later, then retry.",
        )),
    }
}

fn classify(
    repo: &Path,
    head: &str,
    kind: Kind,
    merged: String,
    conflicted: Vec<String>,
    sides: Sides<'_>,
) -> Result<Resolution, Error> {
    let tree = git::text(
        repo,
        &["rev-parse", "--verify", &format!("{head}^{{tree}}")],
        &[],
    )?;
    let changed = names(repo, &merged, &tree)?;
    let mut tier = Tier::Mechanical;
    // A file without a conflict must equal git's merge. Any other change there is new work,
    // also in a file of the certified change: no owner approved it.
    let outside: Vec<String> = changed
        .iter()
        .filter(|path| !conflicted.contains(path))
        .cloned()
        .collect();
    for path in &conflicted {
        if !mechanical(repo, path, &merged, &tree, &sides)? {
            tier = tier.max(Tier::Edited);
        }
    }
    if !outside.is_empty() {
        tier = Tier::Outside;
    }
    let diff = git::run(
        repo,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--binary",
            "--full-index",
            &merged,
            &tree,
            "--",
        ],
        &[],
    )?;
    Ok(Resolution {
        commit: head.to_owned(),
        kind,
        tier,
        added: added_lines(repo, &merged, &tree)?,
        merged,
        conflicted,
        outside,
        diff: crate::sha256(&diff),
    })
}

/// The paths that differ between two tree-ish objects, sorted.
fn names(repo: &Path, from: &str, to: &str) -> Result<Vec<String>, Error> {
    let bytes = git::run(
        repo,
        &[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            from,
            to,
            "--",
        ],
        &[],
    )?;
    let set: BTreeSet<String> = bytes
        .split(|b| *b == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect();
    Ok(set.into_iter().collect())
}

/// The tree entry of `path` in `treeish`: its mode and object id, or `None` when it has none.
fn entry(repo: &Path, treeish: &str, path: &str) -> Result<Option<(String, String)>, Error> {
    let bytes = git::run(
        repo,
        &["ls-tree", "-z", "--full-tree", treeish, "--", path],
        &[],
    )?;
    let line = String::from_utf8_lossy(&bytes);
    let Some(line) = line.split('\0').find(|line| !line.is_empty()) else {
        return Ok(None);
    };
    let Some((header, name)) = line.split_once('\t') else {
        return Ok(None);
    };
    if name != path {
        return Ok(None);
    }
    let fields: Vec<&str> = header.split(' ').collect();
    Ok(match fields.as_slice() {
        [mode, _, oid] => Some(((*mode).to_owned(), (*oid).to_owned())),
        _ => None,
    })
}

/// The bytes of the regular file `path` in `treeish`, or `None` when it holds no such file.
fn blob(repo: &Path, treeish: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
    match entry(repo, treeish, path)? {
        Some((mode, oid)) if mode == "100644" || mode == "100755" => {
            git::run(repo, &["cat-file", "blob", &oid], &[]).map(Some)
        }
        _ => Ok(None),
    }
}

/// Whether the committed `path` takes, in each conflicted hunk of git's merge, one side
/// verbatim or both sides in either order, and keeps the rest of git's merge. A conflict
/// without markers, such as a modify and delete or a binary file, is mechanical when the
/// commit holds one side's version, or neither side's when that side deleted it.
fn mechanical(
    repo: &Path,
    path: &str,
    merged: &str,
    tree: &str,
    sides: &Sides<'_>,
) -> Result<bool, Error> {
    let committed = entry(repo, tree, path)?;
    let marked = entry(repo, merged, path)?;
    let marked_text = blob(repo, merged, path)?;
    // A text conflict: the hunks that git merged on its own must stay as they are, and so
    // must the file's mode.
    if let Some(text) = &marked_text
        && text.windows(7).any(|window| window == b"<<<<<<<")
    {
        let Some(parts) = parse_markers(text) else {
            return Ok(false);
        };
        let same_mode =
            committed.as_ref().map(|(mode, _)| mode) == marked.as_ref().map(|(mode, _)| mode);
        return Ok(same_mode
            && blob(repo, tree, path)?.is_some_and(|committed| takes_sides(&parts, &committed)));
    }
    // A conflict without markers: the commit holds one side's entry, mode and object, or
    // leaves out the path that one side deleted.
    Ok(
        committed == entry(repo, sides.ours, path)?
            || committed == entry(repo, sides.theirs, path)?,
    )
}

/// One piece of a file with conflict markers: text that git merged, or a conflicted hunk with
/// the two sides.
#[derive(Debug, PartialEq, Eq)]
enum Part<'a> {
    Merged(&'a [u8]),
    Conflict { ours: &'a [u8], theirs: &'a [u8] },
}

/// Splits a file with git's conflict markers of the default size into its parts. A base
/// section (`|||||||`) is left out. `None` when the markers do not nest as git writes them.
fn parse_markers(text: &[u8]) -> Option<Vec<Part<'_>>> {
    let mut parts = Vec::new();
    let mut lines = Vec::new();
    let mut at = 0;
    while at < text.len() {
        let end = text[at..]
            .iter()
            .position(|b| *b == b'\n')
            .map_or(text.len(), |n| at + n + 1);
        lines.push((at, end));
        at = end;
    }
    let is = |(start, end): (usize, usize), marker: &[u8], alone: bool| {
        let line = &text[start..end];
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if alone {
            line == marker
        } else {
            line == marker || line.starts_with(&[marker, b" "].concat())
        }
    };
    let mut merged_from = 0;
    let mut index = 0;
    let mut found = false;
    while index < lines.len() {
        if !is(lines[index], b"<<<<<<<", false) {
            index += 1;
            continue;
        }
        found = true;
        let open = lines[index];
        parts.push(Part::Merged(&text[merged_from..open.0]));
        let ours_from = open.1;
        let mut ours_to = None;
        let mut theirs_from = None;
        let mut close = None;
        let mut next = index + 1;
        while next < lines.len() {
            let line = lines[next];
            if is(line, b"<<<<<<<", false) {
                return None;
            }
            if theirs_from.is_none() && is(line, b"|||||||", false) && ours_to.is_none() {
                ours_to = Some(line.0);
            } else if theirs_from.is_none() && is(line, b"=======", true) {
                ours_to.get_or_insert(line.0);
                theirs_from = Some(line.1);
            } else if theirs_from.is_some() && is(line, b">>>>>>>", false) {
                close = Some(line);
                break;
            }
            next += 1;
        }
        let (Some(ours_to), Some(theirs_from), Some(close)) = (ours_to, theirs_from, close) else {
            return None;
        };
        // A side that holds a line like a marker makes the split ambiguous.
        let marker_like = |from: usize, to: usize| {
            lines
                .iter()
                .filter(|(start, end)| *start >= from && *end <= to)
                .any(|line| {
                    [&b"<<<<<<<"[..], b"=======", b">>>>>>>", b"|||||||"]
                        .iter()
                        .any(|marker| is(*line, marker, false))
                })
        };
        if marker_like(ours_from, ours_to) || marker_like(theirs_from, close.0) {
            return None;
        }
        parts.push(Part::Conflict {
            ours: &text[ours_from..ours_to],
            theirs: &text[theirs_from..close.0],
        });
        merged_from = close.1;
        index = next + 1;
    }
    if !found {
        return None;
    }
    parts.push(Part::Merged(&text[merged_from..]));
    Some(parts)
}

/// Whether `committed` is `parts` with each conflict replaced by its first side, its second
/// side, or both sides in either order.
fn takes_sides(parts: &[Part<'_>], committed: &[u8]) -> bool {
    // The positions in `committed` that the parts so far can reach.
    let mut reachable = BTreeSet::from([0usize]);
    for part in parts {
        let choices: Vec<Vec<u8>> = match part {
            Part::Merged(text) => vec![text.to_vec()],
            Part::Conflict { ours, theirs } => vec![
                ours.to_vec(),
                theirs.to_vec(),
                [*ours, *theirs].concat(),
                [*theirs, *ours].concat(),
            ],
        };
        reachable = reachable
            .iter()
            .flat_map(|at| {
                choices.iter().filter_map(move |choice| {
                    committed[*at..]
                        .starts_with(choice)
                        .then_some(at + choice.len())
                })
            })
            .collect();
        if reachable.is_empty() {
            return false;
        }
    }
    reachable.contains(&committed.len())
}

/// For each text path, the line numbers in `to` that a diff from `from` adds.
fn added_lines(repo: &Path, from: &str, to: &str) -> Result<BTreeMap<String, Vec<usize>>, Error> {
    let bytes = git::run(
        repo,
        &[
            "-c",
            "core.quotePath=false",
            "diff",
            "-U0",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--no-color",
            from,
            to,
            "--",
        ],
        &[],
    )?;
    let text = String::from_utf8_lossy(&bytes);
    let mut added: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut path = None;
    let mut header = false;
    for line in text.lines() {
        if line.starts_with("diff --git ") {
            header = true;
        } else if header && let Some(name) = line.strip_prefix("+++ ") {
            path = name.strip_prefix("b/").map(str::to_owned);
            header = false;
        } else if let Some(rest) = line.strip_prefix("@@ ")
            && let Some(path) = &path
            && let Some(new) = rest.split_whitespace().find(|part| part.starts_with('+'))
        {
            let new = &new[1..];
            let (start, count) = new.split_once(',').unwrap_or((new, "1"));
            let (Ok(start), Ok(count)) = (start.parse::<usize>(), count.parse::<usize>()) else {
                continue;
            };
            added
                .entry(path.clone())
                .or_default()
                .extend(start..start + count);
        }
    }
    added.retain(|_, lines| !lines.is_empty());
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_split_into_sides_and_a_committed_text_takes_them() {
        let marked = b"a\n<<<<<<< ours\nB2\n=======\nB1\n>>>>>>> theirs\nc\n";
        let parts = parse_markers(marked).unwrap();
        for (committed, takes) in [
            (&b"a\nB2\nc\n"[..], true),
            (b"a\nB1\nc\n", true),
            (b"a\nB2\nB1\nc\n", true),
            (b"a\nB1\nB2\nc\n", true),
            (b"a\nB3\nc\n", false),
            (b"a\nB2\nB3\nc\n", false),
            (b"a\nc\n", false),
            (marked, false),
        ] {
            assert_eq!(
                takes_sides(&parts, committed),
                takes,
                "{}",
                String::from_utf8_lossy(committed)
            );
        }
        let diff3 = b"<<<<<<< ours\nB2\n||||||| base\nb\n=======\nB1\n>>>>>>> theirs\n";
        assert_eq!(
            parse_markers(diff3).unwrap()[1],
            Part::Conflict {
                ours: b"B2\n",
                theirs: b"B1\n"
            }
        );
        for broken in [
            &b"<<<<<<< a\nx\n=======\n=======\ny\n>>>>>>> b\n"[..],
            &b"plain\n"[..],
            b"<<<<<<< ours\nB2\n",
            b"<<<<<<< a\n<<<<<<< b\n",
        ] {
            assert_eq!(parse_markers(broken), None);
        }
    }
}
