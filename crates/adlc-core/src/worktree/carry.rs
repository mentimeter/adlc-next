//! Continuing this branch in its own worktree (contract 7.1, "Continuing this branch").
//!
//! The core copies the session checkout's uncommitted changes into a managed worktree at the
//! same commit, checks the copy, and only then moves the branch to that worktree. Every step
//! fails closed: when a step fails, the session checkout keeps its branch and its changes.

use super::{
    Carried, HOLD, HandOff, MARKER, Marker, Move, add, claim, idle, list, read, read_text, run_git,
    without_global_attributes,
};
use crate::git::Repo;
use crate::settings::WorktreeMode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Git operations that leave work half done. A copy taken during one could lose state.
const IN_PROGRESS: [&str; 6] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "rebase-merge",
    "rebase-apply",
    "BISECT_LOG",
];

/// The state of a checkout that the copy must keep.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    /// The commit of HEAD.
    head: String,
    /// The tree of the index: what is staged.
    index: String,
    /// The tree of the working files, with untracked files that are not ignored.
    files: String,
}

/// Moves `branch` and its uncommitted changes from the session checkout to a managed worktree.
pub(super) fn hand_off(
    repo: &Repo,
    branch: &str,
    mode: WorktreeMode,
    request: &str,
    now: u64,
) -> Result<HandOff, String> {
    let _lock = super::lock(repo)?;
    let scratch = repo.common_dir.join("adlc-next");
    let top = &repo.top;
    let before = snapshot(top, branch, &scratch)?;
    let (path, admin, reused) = target(repo, &before.head, mode, now)?;
    let undo = |why: String| -> String {
        match restore(&path) {
            Ok(()) => why,
            Err(problem) => format!(
                "{why}; the worktree {} also could not be cleaned ({problem}), and it holds only a copy",
                path.display()
            ),
        }
    };
    if let Err(why) = apply(&path, &before, &scratch) {
        return Err(undo(why));
    }
    // The session checkout must not have changed while the core copied it.
    match snapshot(top, branch, &scratch) {
        Ok(after) if after == before => {}
        Ok(_) => {
            return Err(undo(
                "the checkout changed while adlc-next copied it; nothing moved".into(),
            ));
        }
        Err(why) => return Err(undo(why)),
    }
    // Detach HEAD at the same commit. `update-ref` touches no file and not the index, so this
    // is the only change the session checkout gets. It frees the branch for the worktree.
    let message = format!("adlc-next: move {branch} to {}", path.display());
    if let Err(why) = run_git(
        top,
        &[
            "update-ref",
            "--no-deref",
            "-m",
            &message,
            "HEAD",
            &before.head,
        ],
    ) {
        return Err(undo(why));
    }
    // `--` keeps the branch name from reading as a path. Git refuses a branch name that
    // starts with `-`, so it cannot read as an option.
    if let Err(why) = run_git(&path, &["checkout", "--quiet", branch, "--"]) {
        return Err(undo(give_back(top, &path, branch, &before.head, why)));
    }
    if let Err(why) = claim(
        &admin,
        &before.head,
        now,
        Some(Carried {
            branch: branch.into(),
            request: request.into(),
        }),
    ) {
        // The worktree holds the branch now. Detach it there at the same commit, so the
        // branch is free, then attach the session checkout again.
        let why = match run_git(
            &path,
            &[
                "update-ref",
                "--no-deref",
                "-m",
                "adlc-next: move failed",
                "HEAD",
                &before.head,
            ],
        ) {
            Ok(()) => why,
            Err(detach) => format!("{why}; the worktree keeps {branch} ({detach})"),
        };
        return Err(undo(give_back(top, &path, branch, &before.head, why)));
    }
    Ok(HandOff {
        refresh_tracking: None,
        path,
        reused,
        branch: branch.into(),
        base: before.head,
        notice: None,
        carried: true,
    })
}

/// The file in the shared git folder that records the branches freed for OpenChamber's move.
const MOVES: &str = "moves.json";

/// A branch that the core freed so that OpenChamber can check it out in a new worktree.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Freed {
    branch: String,
    request: String,
    base: String,
    claimed: u64,
}

/// Frees `branch` for OpenChamber's move: the copy checks of [`hand_off`] run, then the session
/// checkout detaches HEAD at the same commit. No file and not the index change. OpenChamber then
/// checks the branch out in its new worktree and carries the changed files there.
pub(super) fn free(repo: &Repo, branch: &str, request: &str, now: u64) -> Result<Move, String> {
    let _lock = super::lock(repo)?;
    let scratch = repo.common_dir.join("adlc-next");
    let top = &repo.top;
    let before = snapshot(top, branch, &scratch)?;
    let carry = changed_files(top)?;
    let path = scratch.join(MOVES);
    let mut freed: Vec<Freed> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    freed.retain(|f| f.branch != branch && now.saturating_sub(f.claimed) < HOLD.as_secs());
    freed.push(Freed {
        branch: branch.into(),
        request: request.into(),
        base: before.head.clone(),
        claimed: now,
    });
    let text = serde_json::to_string(&freed).expect("serializable moves");
    adlc_evidence::write_atomic(&path, text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    let message = format!("adlc-next: free {branch} for a worktree");
    run_git(
        top,
        &[
            "update-ref",
            "--no-deref",
            "-m",
            &message,
            "HEAD",
            &before.head,
        ],
    )?;
    Ok(Move {
        refresh_tracking: None,
        branch: branch.into(),
        base: before.head,
        notice: None,
        carry: Some(carry),
        branch_prefix: None,
    })
}

/// The files with uncommitted changes, untracked files that are not ignored among them.
fn changed_files(top: &Path) -> Result<Vec<String>, String> {
    let status = read_text(
        top,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
        ],
    )
    .ok_or("cannot read git status")?;
    Ok(status
        .split('\0')
        .filter_map(|entry| entry.get(3..))
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect())
}

/// True when the session checkout freed `branch` for OpenChamber's move with this request,
/// less than [`HOLD`] ago.
fn freed(repo: &Repo, branch: &str, request: &str) -> bool {
    let path = repo.common_dir.join("adlc-next").join(MOVES);
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let now = super::now_secs();
    serde_json::from_str::<Vec<Freed>>(&text)
        .unwrap_or_default()
        .iter()
        .any(|f| {
            f.branch == branch
                && f.request.trim() == request.trim()
                && now.saturating_sub(f.claimed) < HOLD.as_secs()
        })
}

/// Attaches `branch` to the session checkout again after a failed move, but only while the
/// worktree does not have it and it still points at `head`. Returns `why`, with what to do
/// when the branch cannot come back.
fn give_back(top: &Path, worktree: &Path, branch: &str, head: &str, why: String) -> String {
    let reference = format!("refs/heads/{branch}");
    let short = &head[..head.len().min(12)];
    let free = read(worktree, &["symbolic-ref", "--quiet", "HEAD"]).as_deref() != Some(&reference)
        && read(top, &["rev-parse", "--verify", "--quiet", &reference]).as_deref() == Some(head);
    let back = if free {
        run_git(
            top,
            &[
                "symbolic-ref",
                "-m",
                "adlc-next: move failed",
                "HEAD",
                &reference,
            ],
        )
    } else {
        Err(format!("{branch} moved or is checked out elsewhere"))
    };
    match back {
        Ok(()) => why,
        Err(back) => format!(
            "{why}; this checkout stays detached at {short} ({back}). Run git checkout {branch} here"
        ),
    }
}

/// True when this checkout is a managed worktree that a hand-off gave the same request on the
/// same branch, or a linked worktree on a branch that the core freed for OpenChamber's move with
/// the same request. The owner then already chose this branch, so `start` does not ask again.
pub fn carried(repo: &Repo, request: &str) -> bool {
    let Some(branch) = &repo.branch else {
        return false;
    };
    // A linked worktree has a `.git` file instead of a folder.
    if repo.top.join(".git").is_file() && freed(repo, branch, request) {
        return true;
    }
    let Some(admin) = read(&repo.top, &["rev-parse", "--absolute-git-dir"]) else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(Path::new(&admin).join(MARKER)) else {
        return false;
    };
    serde_json::from_str::<Marker>(&text)
        .ok()
        .and_then(|marker| marker.carried)
        .is_some_and(|carried| {
            carried.branch == *branch && carried.request.trim() == request.trim()
        })
}

/// Reads the checkout's state and refuses states that a copy cannot keep exactly.
fn snapshot(top: &Path, branch: &str, scratch: &Path) -> Result<Snapshot, String> {
    if read(top, &["symbolic-ref", "--short", "--quiet", "HEAD"]).as_deref() != Some(branch) {
        return Err(format!("the checkout is no longer on {branch}"));
    }
    let head = read(top, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .ok_or_else(|| format!("{branch} has no commit yet"))?;
    for name in IN_PROGRESS {
        let Some(path) = read(top, &["rev-parse", "--git-path", name]) else {
            return Err(format!("cannot read the git folder of {}", top.display()));
        };
        if top.join(path).exists() {
            return Err(format!(
                "a git operation is in progress ({name}); finish or abort it, then send the request again"
            ));
        }
    }
    let unmerged = read_text(top, &["ls-files", "--unmerged"]).ok_or("cannot read the index")?;
    if !unmerged.trim().is_empty() {
        return Err(
            "the index has merge conflicts; resolve them, then send the request again".into(),
        );
    }
    // Hidden index flags hide changes from `git add`, so the copy could miss them.
    let flags = read_text(top, &["ls-files", "-v"]).ok_or("cannot read the index")?;
    if flags
        .lines()
        .any(|line| line.starts_with(|c: char| c.is_ascii_lowercase() || c == 'S'))
    {
        return Err("some files are marked skip-worktree or assume-unchanged, so git cannot see all changes; clear those flags, then send the request again".into());
    }
    let status = read_text(
        top,
        &[
            "status",
            "--porcelain=v2",
            "--untracked-files=no",
            "--ignore-submodules=none",
        ],
    )
    .ok_or("cannot read git status")?;
    if status.lines().any(|line| {
        let mut fields = line.split(' ');
        matches!(fields.next(), Some("1" | "2" | "u"))
            && fields.nth(1).is_some_and(|sub| sub.starts_with('S'))
    }) {
        return Err(
            "a submodule has changes, which a worktree cannot carry; commit or undo them first"
                .into(),
        );
    }
    // The session checkout is the person's own: read it as their git would.
    let (index, files) = trees(top, scratch, Attributes::Person)?;
    Ok(Snapshot { head, index, files })
}

/// Which attributes files git reads when it turns working files into blobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attributes {
    /// The person's global and system attributes files apply, as in their own checkout.
    Person,
    /// Only the repository's attributes apply, as when `run_git` wrote the files.
    Repository,
}

/// The tree of the index and the tree of the working files. Both come from a private copy of
/// the index, so the real index stays byte for byte as it is. The working-file tree holds
/// untracked files that are not ignored, and leaves out deleted files. The copy is removed on
/// every path. The objects that git writes are unreachable, and git's own garbage collection
/// removes them.
fn trees(dir: &Path, scratch: &Path, attributes: Attributes) -> Result<(String, String), String> {
    std::fs::create_dir_all(scratch)
        .map_err(|error| format!("cannot create {}: {error}", scratch.display()))?;
    let temp = scratch.join(format!("carry-{}.index", std::process::id()));
    let index = read(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
    )
    .map(PathBuf::from)
    .ok_or("cannot find the index")?;
    let result = (|| {
        if index.is_file() {
            std::fs::copy(&index, &temp)
                .map_err(|error| format!("cannot copy the index: {error}"))?;
        }
        let staged = output(dir, &["write-tree"], Some(&temp), attributes)?;
        output(dir, &["add", "--all", "--", "."], Some(&temp), attributes)?;
        let files = output(dir, &["write-tree"], Some(&temp), attributes)?;
        Ok((staged, files))
    })();
    let _ = std::fs::remove_file(&temp);
    let _ = std::fs::remove_file(temp.with_extension("index.lock"));
    result
}

/// Picks a clean managed worktree at `head`: an idle one with `reuse` or `ask`, else a new one.
fn target(
    repo: &Repo,
    head: &str,
    mode: WorktreeMode,
    now: u64,
) -> Result<(PathBuf, PathBuf, bool), String> {
    if mode != WorktreeMode::New {
        for managed in list(&repo.common_dir) {
            if idle(&managed, &repo.common_dir, now)
                && run_git(&managed.path, &["checkout", "--quiet", "--detach", head]).is_ok()
                && clean(&managed.path)
            {
                claim(&managed.admin, head, now, None)?;
                return Ok((managed.path, managed.admin, true));
            }
        }
    }
    let (path, admin) = add(repo, head)?;
    // Mark it at once, so a failed copy still leaves a worktree that adlc-next knows.
    claim(&admin, head, now, None)?;
    if !clean(&path) {
        return Err(format!(
            "the new worktree {} has changes right after checkout, probably from a checkout hook; nothing moved",
            path.display()
        ));
    }
    Ok((path, admin, false))
}

/// Writes the snapshot into the clean worktree and checks that it matches exactly.
fn apply(path: &Path, snapshot: &Snapshot, scratch: &Path) -> Result<(), String> {
    in_the_way(path, snapshot)?;
    // A two-way merge from the clean HEAD.
    run_git(path, &["read-tree", "-m", "-u", "HEAD", &snapshot.files])
        .map_err(|why| format!("the changes do not apply cleanly in the worktree: {why}"))?;
    run_git(path, &["read-tree", &snapshot.index])?;
    let _ = run_git(path, &["update-index", "-q", "--refresh"]);
    // `run_git` wrote these files without the person's attributes files; read them the same way.
    let (index, files) = trees(path, scratch, Attributes::Repository)?;
    if index != snapshot.index || files != snapshot.files {
        return Err("the copy in the worktree does not match this checkout; nothing moved".into());
    }
    Ok(())
}

/// Refuses when the copy would replace a file that git does not track in the worktree, such as
/// an ignored build file. Git treats ignored files as expendable; the core does not.
fn in_the_way(path: &Path, snapshot: &Snapshot) -> Result<(), String> {
    let changes = read_text(
        path,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--name-status",
            &snapshot.head,
            &snapshot.files,
        ],
    )
    .ok_or("cannot compare the changes with the worktree")?;
    let mut fields = changes.split('\0').filter(|field| !field.is_empty());
    while let (Some(status), Some(name)) = (fields.next(), fields.next()) {
        if !matches!(status, "A" | "T") {
            continue;
        }
        let relative = Path::new(name);
        // The path itself, and each folder above it that is not a real folder.
        let blocked = relative
            .ancestors()
            .filter(|p| !p.as_os_str().is_empty())
            .find(|p| match std::fs::symlink_metadata(path.join(p)) {
                Ok(meta) => *p == relative || !meta.is_dir(),
                Err(_) => false,
            });
        if let Some(blocked) = blocked {
            if status == "T" && blocked == relative {
                continue;
            }
            return Err(format!(
                "the changes do not apply cleanly in the worktree: {} already has {}, which git does not track there",
                path.display(),
                blocked.display()
            ));
        }
    }
    Ok(())
}

/// Puts the worktree back to its clean HEAD. It was clean before the copy, so this removes
/// only the copy.
fn restore(path: &Path) -> Result<(), String> {
    run_git(path, &["reset", "--quiet", "--hard"])?;
    run_git(path, &["clean", "--quiet", "-d", "--force"])
}

fn clean(path: &Path) -> bool {
    read_text(
        path,
        &[
            "status",
            "--porcelain",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ],
    )
    .is_some_and(|text| text.is_empty())
}

/// Runs the person's git and returns its trimmed output. `index` sets a private index file.
fn output(
    dir: &Path,
    args: &[&str],
    index: Option<&Path>,
    attributes: Attributes,
) -> Result<String, String> {
    let mut command = Command::new("git");
    if attributes == Attributes::Repository {
        without_global_attributes(&mut command);
    }
    command
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let _refs = adlc_evidence::git_runs(&command);
    let out = command
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(format!(
            "git {} failed: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}
