//! The repository files that the Appendix checks run stay as they were at
//! plan approval (§2, "Checks freeze at approval").
//!
//! [`adlc_paths::run_files`] reads the files that each check command runs.
//! `build` compares each such file inside the repository with the same path at
//! the approval's plan commit. A changed, added or removed file stops `build`
//! before any check runs. So does a check whose files the scan cannot name.
//! A file in the run's freeze record, such as a test that `test-first` wrote,
//! keeps that freeze instead: the core checks it against the record.

use crate::{PackError, changes};
use adlc_ticket::{Problem, spec::Check};
use std::path::Path;

/// Links followed from one run file before the scan gives up.
const MAX_LINKS: usize = 8;

/// How a path looks in a tree: a file with its blob id, a link with its
/// target text, a folder, or nothing.
#[derive(Debug, PartialEq, Eq)]
enum Entry {
    Missing,
    File(String),
    Link(Vec<u8>),
    Folder,
}

/// One problem with the files that a check runs.
pub(crate) enum RunFile {
    /// A file that the check runs changed, was added or was removed after the approval.
    /// `owner` is the short sentence for the owner. `key` names the file's current state.
    Changed {
        problem: Problem,
        owner: String,
        key: String,
    },
    /// The core cannot compare the files that the check runs. This does not depend on a
    /// change since the approval.
    Unverified(Problem),
}

/// The problems with the files that `checks` run, compared with `commit`, in check order.
/// The paths in `frozen` are in the run's freeze record and are not compared.
pub(crate) fn changed_run_files(
    top: &Path,
    commit: &str,
    checks: &[Check],
    frozen: &[String],
) -> Result<Vec<RunFile>, PackError> {
    let mut problems = Vec::new();
    let root = top.canonicalize().unwrap_or_else(|_| top.to_path_buf());
    for check in checks {
        let found = adlc_paths::run_files::run_files(&root, &check.command);
        if let Some(why) = found.unknown {
            problems.push(RunFile::Unverified(problem(
                check,
                format!(
                    "Check {} runs a file that the core cannot name: {why}. The review sees each repository file that a check runs and that changed after the approval.",
                    check.number
                ),
                format!(
                    "Ask the owner to approve the plan again with Check {} rewritten to name each file it runs, such as `sh scripts/check.sh`.",
                    check.number
                ),
            )));
            continue;
        }
        let mut queue: Vec<String> = found
            .paths
            .iter()
            .filter_map(|path| relative(&root, path))
            .collect();
        let mut seen = Vec::new();
        while let Some(path) = queue.pop() {
            if seen.contains(&path) {
                continue;
            }
            seen.push(path.clone());
            if frozen.contains(&path) {
                continue;
            }
            if let Some(changed) = compare(top, &root, commit, check, &path, &mut queue)? {
                problems.push(changed);
                break;
            }
            if seen.len() > found.paths.len() + MAX_LINKS {
                problems.push(RunFile::Unverified(problem(
                    check,
                    format!(
                        "Check {} runs `{path}` through more links than the core follows.",
                        check.number
                    ),
                    format!(
                        "Ask the owner to approve the plan again with Check {} naming the file it runs, not a chain of links.",
                        check.number
                    ),
                )));
                break;
            }
        }
    }
    Ok(problems)
}

/// The path inside the repository, with `/` separators, or `None` outside it.
fn relative(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let text = relative.to_string_lossy().replace('\\', "/");
    // The git folder is not a repository file.
    let metadata = text.split('/').next() == Some(".git");
    (!text.is_empty() && !metadata).then_some(text)
}

fn compare(
    top: &Path,
    root: &Path,
    commit: &str,
    check: &Check,
    path: &str,
    queue: &mut Vec<String>,
) -> Result<Option<RunFile>, PackError> {
    let approved = approved_entry(top, commit, path)?;
    let current = current_entry(top, path)?;
    if let Entry::Link(_) = current
        && let Ok(target) = top.join(path).canonicalize()
        && let Some(target) = relative(root, &target)
    {
        // The link's own text is compared below. Its target runs too.
        queue.push(target);
    }
    if approved == current || matches!((&approved, &current), (Entry::Folder, Entry::Folder)) {
        return Ok(None);
    }
    if approved == Entry::Missing && build_output(top, commit, path)? {
        return Ok(None);
    }
    let short = &commit[..12.min(commit.len())];
    let (what, next) = match (&approved, &current) {
        (Entry::Missing, _) => (
            "was added after the owner approved the plan".to_string(),
            format!(
                "Remove `{path}`, or ask the owner to approve the plan again so that the approval covers it."
            ),
        ),
        (_, Entry::Missing) => (
            "was removed after the owner approved the plan".to_string(),
            format!("Restore `{path}` with `git checkout {short} -- {path}`, then call done."),
        ),
        _ => (
            "changed after the owner approved the plan".to_string(),
            format!(
                "Restore `{path}` with `git checkout {short} -- {path}`, then call done. If the change must edit it, ask the owner to approve the plan again."
            ),
        ),
    };
    let owner = format!(
        "Check {} runs `{}`, which {what}.",
        check.number,
        crate::steps::capped(path)
    );
    let state = match &current {
        Entry::Missing => "missing".to_string(),
        Entry::File(id) => format!("file {id}"),
        Entry::Link(target) => format!("link {}", String::from_utf8_lossy(target)),
        Entry::Folder => "folder".to_string(),
    };
    Ok(Some(RunFile::Changed {
        problem: problem(
            check,
            format!(
                "Check {} runs `{path}`, which {what}. The review sees each repository file that a check runs and that changed after the approval.",
                check.number
            ),
            next,
        ),
        owner,
        key: format!("{path}: {state}"),
    }))
}

fn problem(check: &Check, message: String, next: String) -> Problem {
    Problem {
        file: "spec.md",
        line: Some(check.line),
        message,
        next,
    }
}

fn unreadable(what: String) -> PackError {
    PackError::new(
        what,
        "Check that git can read the repository and the approved plan commit, then call done.",
    )
}

fn approved_entry(top: &Path, commit: &str, path: &str) -> Result<Entry, PackError> {
    let output = changes::git(top, &["ls-tree", "-z", commit, "--", path])?;
    if !output.status.success() {
        return Err(unreadable(format!(
            "Cannot read `{path}` at the approved plan commit {commit}."
        )));
    }
    let Some(line) = output.stdout.split(|b| *b == 0).next() else {
        return Ok(Entry::Missing);
    };
    let text = String::from_utf8_lossy(line);
    let Some((meta, name)) = text.split_once('\t') else {
        return Ok(Entry::Missing);
    };
    // `ls-tree` lists the parent's entry for a path below a file. Only an
    // exact name is this path.
    if name != path {
        return Ok(Entry::Missing);
    }
    let mut parts = meta.split(' ');
    let (Some(mode), Some(kind), Some(id)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(unreadable(format!(
            "Cannot read `{path}` at the approved plan commit {commit}."
        )));
    };
    Ok(match (mode, kind) {
        ("120000", _) => {
            let blob = changes::git(top, &["cat-file", "blob", id])?;
            if !blob.status.success() {
                return Err(unreadable(format!(
                    "Cannot read the link `{path}` at the approved plan commit {commit}."
                )));
            }
            Entry::Link(blob.stdout)
        }
        (_, "tree") => Entry::Folder,
        // A submodule is not a file of this repository.
        (_, "commit") => Entry::Folder,
        _ => Entry::File(id.to_string()),
    })
}

fn current_entry(top: &Path, path: &str) -> Result<Entry, PackError> {
    let full = top.join(path);
    let metadata = match std::fs::symlink_metadata(&full) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Entry::Missing),
        // A path below a file is missing too.
        Err(_) if full.ancestors().skip(1).any(Path::is_file) => return Ok(Entry::Missing),
        Err(error) => return Err(unreadable(format!("Cannot read `{path}`: {error}."))),
    };
    if metadata.file_type().is_symlink() {
        let target = std::fs::read_link(&full)
            .map_err(|error| unreadable(format!("Cannot read the link `{path}`: {error}.")))?;
        return Ok(Entry::Link(
            target.to_string_lossy().replace('\\', "/").into_bytes(),
        ));
    }
    if metadata.is_dir() {
        return Ok(Entry::Folder);
    }
    // Hash the file as `git add` would store it, with the same filters.
    let output = changes::git(top, &["hash-object", "--", path])?;
    if !output.status.success() {
        return Err(unreadable(format!("Cannot hash `{path}` with git.")));
    }
    Ok(Entry::File(
        String::from_utf8_lossy(&output.stdout).trim().to_string(),
    ))
}

/// A path that git ignores, under ignore files that did not change since
/// approval, is a build output, such as `target/debug/tool`. The change builds
/// it, as it builds the code that `cargo test` runs.
fn build_output(top: &Path, commit: &str, path: &str) -> Result<bool, PackError> {
    if !changes::git(top, &["check-ignore", "-q", "--no-index", "--", path])?
        .status
        .success()
    {
        return Ok(false);
    }
    let ignore_files = ":(glob)**/.gitignore";
    let changed = changes::git(top, &["diff", "--quiet", commit, "--", ignore_files])?;
    let untracked = changes::git(
        top,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "--",
            ignore_files,
        ],
    )?;
    Ok(changed.status.success() && untracked.status.success() && untracked.stdout.is_empty())
}
