use crate::Result;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
};

fn trusted_error(error: adlc_evidence::Error) -> String {
    format!("Cannot locate trusted git for review: {error}")
}

/// Trusted git for object and ref reads. These never read working-tree content.
pub(crate) fn command(top: &Path) -> Result<Command> {
    let mut command = adlc_evidence::git_read_command(top).map_err(trusted_error)?;
    command.stdin(Stdio::null());
    Ok(command)
}

/// Trusted git for the snapshot commit and its retention ref.
pub(crate) fn write_command(top: &Path) -> Result<Command> {
    let mut command = adlc_evidence::git_write_command(top).map_err(trusted_error)?;
    command.stdin(Stdio::null());
    Ok(command)
}

/// Trusted git for the working-tree read. Clone filters and config-defined hooks are
/// blank, and the stat, line-ending and exclude settings do not come from clone config.
fn tree_command(top: &Path) -> Result<impl Fn() -> Command> {
    let (reader, autocrlf) =
        adlc_evidence::GitReader::open_with_checkout(top).map_err(trusted_error)?;
    Ok(move || {
        let mut command = reader.command();
        command.stdin(Stdio::null()).args([
            "-c",
            "core.checkStat=default",
            "-c",
            "core.trustctime=true",
            "-c",
            "core.ignoreStat=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            if cfg!(windows) {
                "core.excludesFile=NUL"
            } else {
                "core.excludesFile=/dev/null"
            },
            "-c",
            if autocrlf {
                "core.autocrlf=true"
            } else {
                "core.autocrlf=false"
            },
        ]);
        #[cfg(unix)]
        command.args(["-c", "core.fileMode=true", "-c", "core.symlinks=true"]);
        command
    })
}
pub(crate) fn output(command: &mut Command) -> Result<Vec<u8>> {
    let _refs = adlc_evidence::git_runs(command);
    let output = command
        .output()
        .map_err(|e| format!("Cannot run git for review: {e}. Fix the cause, then retry done."))?;
    if !output.status.success() {
        return Err("Git could not build the review snapshot. Check the run base and repository, then retry done.".into());
    }
    Ok(output.stdout)
}
/// An object read with [`command`]. A read whose output depends only on objects that it
/// names by full id runs once per request.
pub(crate) fn read(top: &Path, args: &[&str]) -> Result<Vec<u8>> {
    adlc_evidence::reuse_object_output(top, args, || output(command(top)?.args(args)))
}
pub(crate) fn text(top: &Path, args: &[&str]) -> Result<String> {
    String::from_utf8(read(top, args)?)
        .map_err(|_| "Review input is not UTF-8. Use UTF-8 paths and text and retry done.".into())
}
/// The git folder of the checkout at `top`. A request does not move it, so it is read once per
/// request ([`adlc_evidence::reuse_layout_read`]).
fn git_dir(top: &Path) -> Result<String> {
    adlc_evidence::reuse_layout_read(top, "absolute-git-dir", || {
        text(top, &["rev-parse", "--absolute-git-dir"])
    })
}
pub(crate) fn object(id: &str) -> Result<()> {
    if !adlc_evidence::object_id(id) {
        return Err("Invalid review tree id. Restore the run base and retry done.".into());
    }
    Ok(())
}
pub fn tree(top: &Path) -> Result<String> {
    tree_in(top, None)
}

/// [`tree`], dropping unchanged untracked files that `run_dir`'s ignore baseline exempts
/// (such as files hidden only by `core.excludesFile` or an untracked `.gitignore`).
pub fn tree_in(top: &Path, run_dir: Option<&Path>) -> Result<String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let git_dir = git_dir(top)?;
    let index = Path::new(git_dir.trim()).join(format!(
        "review-index-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _remove = Remove(index.clone());
    let head = command(top)?
        .args(["rev-parse", "--verify", "--quiet", "HEAD^{tree}"])
        .output()
        .map_err(|_| "Cannot inspect HEAD for review. Check git and retry done.".to_string())?;
    let start = if head.status.success() {
        "HEAD"
    } else if head.status.code() == Some(1) {
        "--empty"
    } else {
        return Err("Cannot inspect HEAD for review. Check git and retry done.".into());
    };
    let git = tree_command(top)?;
    output(
        git()
            .env("GIT_INDEX_FILE", &index)
            .args(["read-tree", start]),
    )?;
    output(
        git()
            .env("GIT_INDEX_FILE", &index)
            .args(["add", "-A", "--", "."]),
    )?;
    if let Some(run_dir) = run_dir
        && let Some(baseline) = adlc_evidence::ignore_baseline::saved(run_dir)
        && !baseline.is_empty()
    {
        let exempt = baseline
            .exempt(top)
            .map_err(|e| format!("{} {}", e.message, e.next))?;
        if !exempt.is_empty() {
            let input: Vec<u8> = exempt
                .iter()
                .flat_map(|path| path.trim_end_matches('/').bytes().chain([0]))
                .collect();
            let mut remove = git();
            remove
                .env("GIT_INDEX_FILE", &index)
                .stdin(Stdio::piped())
                .args(["update-index", "--force-remove", "-z", "--stdin"]);
            let result = adlc_evidence::git_output(&mut remove, &input).map_err(|e| {
                format!("Cannot run git for review: {e}. Fix the cause, then retry done.")
            })?;
            if !result.status.success() {
                return Err(
                    "Git could not build the review snapshot. Check the run base and repository, then retry done."
                        .into(),
                );
            }
        }
    }
    let tree = String::from_utf8(output(
        git().env("GIT_INDEX_FILE", &index).args(["write-tree"]),
    )?)
    .map_err(|_| "Cannot read review tree. Check git and retry done.".to_string())?;
    Ok(tree.trim().into())
}
/// A commit of the working tree as it is now, tracked and untracked files that git does not
/// ignore, edits that are not committed included. Its parent is `HEAD`, when there is one. A
/// local command uses it to read a config and a pack, or to name the tree that it measures. The
/// commit has no ref: git collects it when nothing names it.
pub fn working_commit(top: &Path) -> Result<String> {
    let tree = tree(top)?;
    let mut command = write_command(top)?;
    command.args([
        "-c",
        "commit.gpgsign=false",
        "commit-tree",
        &tree,
        "-m",
        "Working tree",
    ]);
    let head = command_head(top)?;
    if let Some(head) = &head {
        command.args(["-p", head]);
    }
    let commit = String::from_utf8(output(&mut command)?)
        .map_err(|_| "Cannot read the working tree commit. Check git and retry.".to_string())?;
    Ok(commit.trim().to_owned())
}

fn command_head(top: &Path) -> Result<Option<String>> {
    let found = command(top)?
        .args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
        .output()
        .map_err(|_| "Cannot inspect HEAD. Check git and retry.".to_string())?;
    Ok(found
        .status
        .success()
        .then(|| String::from_utf8_lossy(&found.stdout).trim().to_owned()))
}

/// A bare scratch repository that shares the clone's object store. A diff that runs in it
/// reads no `.gitattributes` file of the working tree or the index, and no `info/attributes`
/// file. So an attribute never changes what a reviewer sees.
pub(crate) struct Plain {
    top: PathBuf,
    dir: PathBuf,
    objects: PathBuf,
}

impl Drop for Plain {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Plain {
    pub(crate) fn open(top: &Path) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        const PREPARE: &str = "Cannot prepare the review diff. Check that the git folder is writable, then retry done.";
        let git_dir = git_dir(top)?;
        let objects = text(
            top,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "objects",
            ],
        )?;
        let format = text(top, &["rev-parse", "--show-object-format"])?;
        let dir = Path::new(git_dir.trim_end_matches(['\r', '\n'])).join(format!(
            "adlc-review-plain-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let plain = Self {
            top: top.to_path_buf(),
            dir,
            objects: PathBuf::from(objects.trim_end_matches(['\r', '\n'])),
        };
        let config = if format.trim() == "sha256" {
            "[core]\n\trepositoryformatversion = 1\n\tbare = true\n[extensions]\n\tobjectformat = sha256\n"
        } else {
            "[core]\n\trepositoryformatversion = 0\n\tbare = true\n"
        };
        std::fs::create_dir_all(plain.dir.join("refs"))
            .and_then(|()| std::fs::write(plain.dir.join("HEAD"), "ref: refs/heads/unused\n"))
            .and_then(|()| std::fs::write(plain.dir.join("config"), config))
            .map_err(|_| PREPARE.to_string())?;
        Ok(plain)
    }

    fn command(&self) -> Result<Command> {
        let mut command = command(&self.top)?;
        command
            .env("GIT_DIR", &self.dir)
            .env("GIT_OBJECT_DIRECTORY", &self.objects);
        Ok(command)
    }

    /// The diff from `from` to `to` as bytes, of one path or of every path. Git reads each
    /// file as text, so no attribute and no content turns a file into `Binary files differ`.
    pub(crate) fn diff(&self, from: &str, to: &str, path: Option<&str>) -> Result<Vec<u8>> {
        object(from)?;
        object(to)?;
        output(
            self.command()?
                .args([
                    "-c",
                    "core.quotePath=false",
                    "--literal-pathspecs",
                    "diff",
                    "--no-color",
                    "--text",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-renames",
                    "--unified=0",
                    from,
                    to,
                    "--",
                ])
                .args(path),
        )
    }
}

pub fn unified_diff(top: &Path, from: &str, to: &str) -> Result<String> {
    String::from_utf8(Plain::open(top)?.diff(from, to, None)?)
        .map_err(|_| "Review input is not UTF-8. Use UTF-8 paths and text and retry done.".into())
}
pub fn paths(top: &Path, from: &str, to: &str) -> Result<Vec<String>> {
    diff_paths(top, from, to, &[])
}

pub(crate) fn added_paths(top: &Path, base: &str, tree: &str) -> Result<Vec<String>> {
    diff_paths(top, base, tree, &["--diff-filter=A"])
}

/// The paths that `tree` adds or edits, compared with `base`.
pub(crate) fn added_or_edited_paths(top: &Path, base: &str, tree: &str) -> Result<Vec<String>> {
    diff_paths(top, base, tree, &["--diff-filter=AM"])
}

pub(crate) fn present_paths(top: &Path, tree: &str, paths: &[String]) -> Result<Vec<String>> {
    object(tree)?;
    if paths.is_empty() {
        return Ok(vec![]);
    }
    let bytes = output(
        command(top)?
            .args([
                "--literal-pathspecs",
                "ls-tree",
                "-r",
                "--name-only",
                "-z",
                tree,
                "--",
            ])
            .args(paths),
    )?;
    bytes
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| {
            String::from_utf8(p.to_vec())
                .map_err(|_| "A changed path is not UTF-8. Rename it and retry done.".to_string())
        })
        .collect()
}

/// The tree of `HEAD`, or `None` before the first commit.
pub(crate) fn head_tree(top: &Path) -> Result<Option<String>> {
    let head = command(top)?
        .args(["rev-parse", "--verify", "--quiet", "HEAD^{tree}"])
        .output()
        .map_err(|_| "Cannot inspect HEAD for review. Check git and retry done.".to_string())?;
    match head.status.code() {
        Some(0) => String::from_utf8(head.stdout)
            .map(|tree| Some(tree.trim().to_string()))
            .map_err(|_| "Cannot inspect HEAD for review. Check git and retry done.".into()),
        Some(1) => Ok(None),
        _ => Err("Cannot inspect HEAD for review. Check git and retry done.".into()),
    }
}

/// The given paths that the index holds.
pub(crate) fn indexed_paths(top: &Path, paths: &[String]) -> Result<Vec<String>> {
    if paths.is_empty() {
        return Ok(vec![]);
    }
    let bytes = output(
        command(top)?
            .args(["--literal-pathspecs", "ls-files", "-z", "--cached", "--"])
            .args(paths),
    )?;
    bytes
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| {
            String::from_utf8(p.to_vec())
                .map_err(|_| "A changed path is not UTF-8. Rename it and retry done.".to_string())
        })
        .collect()
}

fn diff_paths(top: &Path, from: &str, to: &str, options: &[&str]) -> Result<Vec<String>> {
    object(from)?;
    object(to)?;
    let bytes = output(
        command(top)?
            .args(["diff", "--name-only", "--no-renames", "-z"])
            .args(options)
            .args([from, to, "--"]),
    )?;
    let mut paths = bytes
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| {
            String::from_utf8(p.to_vec())
                .map_err(|_| "A changed path is not UTF-8. Rename it and retry done.".to_string())
        })
        .collect::<Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}
