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
    let head = adlc_evidence::git_output(
        command(top)?.args(["rev-parse", "--verify", "--quiet", "HEAD^{tree}"]),
        &[],
    )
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
    let found = adlc_evidence::git_output(
        command(top)?.args(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]),
        &[],
    )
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
        self.diff_of(from, to, path.as_slice())
    }

    /// [`Plain::diff`] of each of `paths`, keyed by path, from one git start for each group
    /// of paths that fits a short command line. A path whose part of the joint diff cannot be
    /// found, such as a path that git quotes, gets a diff of its own. The joint diff writes
    /// the same bytes for each path as a diff of that path alone.
    pub(crate) fn diffs(
        &self,
        from: &str,
        to: &str,
        paths: &[String],
    ) -> Result<std::collections::HashMap<String, Vec<u8>>> {
        // Windows limits a command line to 32,767 characters.
        const GROUP_BYTES: usize = 8 * 1024;
        let mut found = std::collections::HashMap::new();
        let mut rest = paths;
        while !rest.is_empty() {
            let mut bytes = 0;
            let size = rest
                .iter()
                .take_while(|path| {
                    bytes += path.len() + 1;
                    bytes <= GROUP_BYTES
                })
                .count()
                .max(1);
            let (group, after) = rest.split_at(size);
            rest = after;
            let group: Vec<&str> = group.iter().map(String::as_str).collect();
            if let [path] = group.as_slice() {
                found.insert((*path).to_string(), self.diff_of(from, to, &group)?);
                continue;
            }
            let joint = self.diff_of(from, to, &group)?;
            let mut parts = split_diff(&joint);
            for path in group {
                let diff = match parts.remove(path) {
                    Some(part) => part.to_vec(),
                    None => self.diff_of(from, to, &[path])?,
                };
                found.insert(path.to_string(), diff);
            }
        }
        Ok(found)
    }

    fn diff_of(&self, from: &str, to: &str, paths: &[&str]) -> Result<Vec<u8>> {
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
                .args(paths),
        )
    }
}

/// The parts of a diff of several paths, keyed by path. A part starts at its
/// `diff --git a/<path> b/<path>` line; every other line of a part starts with a fixed
/// prefix, such as a space, `+`, `-`, `@@` or a header word, so a part ends only where the
/// next one starts. A type change writes two parts for one path, one after the other, and
/// they stay together. A part whose header git quotes is left out.
fn split_diff(joint: &[u8]) -> std::collections::HashMap<&str, &[u8]> {
    const HEADER: &[u8] = b"diff --git ";
    let starts: Vec<usize> = (0..joint.len())
        .filter(|&at| (at == 0 || joint[at - 1] == b'\n') && joint[at..].starts_with(HEADER))
        .chain([joint.len()])
        .collect();
    let mut parts = std::collections::HashMap::new();
    let mut last: Option<(&str, usize)> = None;
    for pair in starts.windows(2) {
        let path = part_path(&joint[pair[0]..pair[1]]);
        let start = match (last, path) {
            (Some((before, start)), Some(path)) if before == path => start,
            _ => pair[0],
        };
        last = path.map(|path| (path, start));
        if let Some(path) = path {
            parts.insert(path, &joint[start..pair[1]]);
        }
    }
    parts
}

/// The path in the `diff --git a/<path> b/<path>` line that starts `part`.
fn part_path(part: &[u8]) -> Option<&str> {
    let line = part
        .strip_prefix(b"diff --git ")?
        .split(|b| *b == b'\n')
        .next()?;
    let named = line.strip_prefix(b"a/")?;
    // `<path> b/<path>`: the path is the first half, less the ` b/` between them.
    let width = named.len().checked_sub(3)? / 2;
    let (path, rest) = named.split_at(width);
    if rest.strip_prefix(b" b/")? != path {
        return None;
    }
    std::str::from_utf8(path).ok()
}

pub fn unified_diff(top: &Path, from: &str, to: &str) -> Result<String> {
    String::from_utf8(Plain::open(top)?.diff(from, to, None)?)
        .map_err(|_| "Review input is not UTF-8. Use UTF-8 paths and text and retry done.".into())
}
pub fn paths(top: &Path, from: &str, to: &str) -> Result<Vec<String>> {
    diff_paths(top, from, to, b"")
}

pub(crate) fn added_paths(top: &Path, base: &str, tree: &str) -> Result<Vec<String>> {
    diff_paths(top, base, tree, b"A")
}

/// The paths that `tree` adds or edits, compared with `base`.
pub(crate) fn added_or_edited_paths(top: &Path, base: &str, tree: &str) -> Result<Vec<String>> {
    diff_paths(top, base, tree, b"AM")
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
    let head = adlc_evidence::git_output(
        command(top)?.args(["rev-parse", "--verify", "--quiet", "HEAD^{tree}"]),
        &[],
    )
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

/// The paths that differ from `from` to `to`, in sorted order. `statuses` keeps only the
/// changes of those kinds, such as `A` for an added path; empty keeps every change. The list
/// comes from the raw diff of the two trees, which the request's object batch answers
/// without a git start (see the contract's object reads within a request). A changed
/// submodule entry is always listed.
fn diff_paths(top: &Path, from: &str, to: &str, statuses: &[u8]) -> Result<Vec<String>> {
    object(from)?;
    object(to)?;
    let raw = read(
        top,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--ignore-submodules=none",
            "--raw",
            "--no-abbrev",
            "-z",
            from,
            to,
            "--",
        ],
    )?;
    const UNREAD: &str = "Cannot read the review diff. Check git and retry done.";
    let mut fields = raw.split(|b| *b == 0);
    let mut paths = vec![];
    while let Some(header) = fields.next().filter(|header| !header.is_empty()) {
        let status = *header
            .strip_prefix(b":")
            .and_then(|header| header.rsplit(|b| *b == b' ').next())
            .and_then(|status| status.first())
            .ok_or_else(|| UNREAD.to_string())?;
        let path = fields
            .next()
            .filter(|path| !path.is_empty())
            .ok_or_else(|| UNREAD.to_string())?;
        if statuses.is_empty() || statuses.contains(&status) {
            paths.push(String::from_utf8(path.to_vec()).map_err(|_| {
                "A changed path is not UTF-8. Rename it and retry done.".to_string()
            })?);
        }
    }
    paths.sort();
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use adlc_conformance::fixture::Scratch;

    fn git(top: &Path, args: &[&str]) -> Vec<u8> {
        let out = adlc_conformance::test_env::git()
            .args(args)
            .current_dir(top)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        out.stdout
    }

    fn names(bytes: Vec<u8>) -> Vec<String> {
        let mut names: Vec<String> = bytes
            .split(|b| *b == 0)
            .filter(|name| !name.is_empty())
            .map(|name| String::from_utf8(name.to_vec()).unwrap())
            .collect();
        names.sort();
        names
    }

    /// Each row is a path and its content before and after; `None` is no file. The path list
    /// matches `git diff --name-only`, and the joint diff gives each path the bytes of a diff
    /// of that path alone.
    #[test]
    fn a_joint_diff_gives_each_path_the_bytes_of_its_own_diff() {
        type Row<'a> = (&'a str, Option<&'a [u8]>, Option<&'a [u8]>);
        let rows: &[Row] = &[
            ("src/a.rs", Some(b"one\ntwo\n"), Some(b"one\nthree\n")),
            ("new.txt", None, Some(b"added\n")),
            ("gone.txt", Some(b"removed\n"), None),
            ("empty.txt", None, Some(b"")),
            ("x b/x b/x", Some(b"old\n"), Some(b"new\n")),
            ("with space.txt", Some(b"old\n"), Some(b"new\n")),
            ("q\"uote.txt", Some(b"old\n"), Some(b"new\n")),
            ("caf\u{e9}.txt", None, Some(b"new\n")),
            ("bin.dat", Some(b"a\0b\n"), Some(b"a\0c\n")),
            (
                "diff --git a/x b/x",
                Some(b"diff --git a/y b/y\n"),
                Some(b"\ndiff --git a/z b/z\n"),
            ),
        ];
        let top = Scratch::temp("adlc-review-joint-diff");
        git(&top, &["init", "-q", "--initial-branch=master"]);
        let place = |path: &str, bytes: Option<&[u8]>| {
            let file = top.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            match bytes {
                Some(bytes) => std::fs::write(&file, bytes).unwrap(),
                None => {
                    let _ = std::fs::remove_file(&file);
                }
            }
        };
        for (path, before, _) in rows {
            place(path, *before);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            place("link", Some(b"a file\n"));
            place("run.sh", Some(b"echo\n"));
            std::fs::set_permissions(top.join("run.sh"), std::fs::Permissions::from_mode(0o644))
                .unwrap();
        }
        git(&top, &["add", "-A"]);
        let base = String::from_utf8(git(&top, &["write-tree"])).unwrap();
        let base = base.trim();
        for (path, _, after) in rows {
            place(path, *after);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::remove_file(top.join("link")).unwrap();
            std::os::unix::fs::symlink("src/a.rs", top.join("link")).unwrap();
            std::fs::set_permissions(top.join("run.sh"), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        git(&top, &["add", "-A"]);
        let after = String::from_utf8(git(&top, &["write-tree"])).unwrap();
        let after = after.trim();
        let listed = |filter: &str| {
            let mut args = vec!["-c", "core.quotePath=false", "diff", "--name-only", "-z"];
            args.extend([filter, base, after, "--"].iter().filter(|a| !a.is_empty()));
            names(git(&top, &args))
        };
        let changed = paths(&top, base, after).unwrap();
        assert_eq!(changed, listed(""));
        assert_eq!(
            added_paths(&top, base, after).unwrap(),
            listed("--diff-filter=A")
        );
        assert_eq!(
            added_or_edited_paths(&top, base, after).unwrap(),
            listed("--diff-filter=AM")
        );
        let plain = Plain::open(&top).unwrap();
        let joint = plain.diffs(base, after, &changed).unwrap();
        assert_eq!(joint.len(), changed.len());
        for path in &changed {
            let alone = plain.diff(base, after, Some(path)).unwrap();
            assert!(!alone.is_empty(), "{path}");
            assert_eq!(
                String::from_utf8_lossy(&joint[path]),
                String::from_utf8_lossy(&alone),
                "{path}"
            );
        }
    }
}
