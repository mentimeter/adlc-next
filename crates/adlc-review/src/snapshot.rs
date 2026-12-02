use crate::Result;
use std::{
    path::Path,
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
    let reader = adlc_evidence::GitReader::open(top).map_err(trusted_error)?;
    let autocrlf = reader.checkout_autocrlf().map_err(trusted_error)?;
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
    let output = command
        .output()
        .map_err(|_| "Cannot run git for review. Install git and retry done.".to_string())?;
    if !output.status.success() {
        return Err("Git could not build the review snapshot. Check the run base and repository, then retry done.".into());
    }
    Ok(output.stdout)
}
pub(crate) fn text(top: &Path, args: &[&str]) -> Result<String> {
    String::from_utf8(output(command(top)?.args(args))?)
        .map_err(|_| "Review input is not UTF-8. Use UTF-8 paths and text and retry done.".into())
}
pub(crate) fn object(id: &str) -> Result<()> {
    if ![40, 64].contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid review tree id. Restore the run base and retry done.".into());
    }
    Ok(())
}
pub fn tree(top: &Path) -> Result<String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let git_dir = text(top, &["rev-parse", "--absolute-git-dir"])?;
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
    let tree = String::from_utf8(output(
        git().env("GIT_INDEX_FILE", &index).args(["write-tree"]),
    )?)
    .map_err(|_| "Cannot read review tree. Check git and retry done.".to_string())?;
    Ok(tree.trim().into())
}
pub fn unified_diff(top: &Path, from: &str, to: &str) -> Result<String> {
    object(from)?;
    object(to)?;
    text(
        top,
        &[
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--unified=0",
            from,
            to,
            "--",
        ],
    )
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
