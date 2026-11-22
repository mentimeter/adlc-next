//! Finding the repository, its shared git folder and the current branch.

use crate::refusal::Refusal;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// Where a request runs. Looked up on every request.
#[derive(Debug, Clone, PartialEq)]
pub struct Repo {
    /// The root of the working tree: checks run here.
    pub top: PathBuf,
    /// The git folder shared by all worktrees: run state lives here.
    pub common_dir: PathBuf,
    /// The current branch; `None` on a detached HEAD.
    pub branch: Option<String>,
}

/// Finds the repository that holds `cwd`. Refuses `no-repo` outside one.
pub fn discover(cwd: &Path) -> Result<Repo, Refusal> {
    let out = git(cwd, &["rev-parse", "--show-toplevel", "--git-common-dir"])?;
    let mut lines = out.lines();
    let (Some(top), Some(common)) = (lines.next(), lines.next()) else {
        return Err(no_repo(cwd, "git printed an unexpected answer"));
    };
    // The shared git folder may be relative to where git ran.
    // Capture a stable path before a step can move the caller's directory.
    let common_dir = plain_path(
        cwd.join(common)
            .canonicalize()
            .map_err(|e| no_repo(cwd, &format!("cannot resolve the shared git folder: {e}")))?,
    );
    // `symbolic-ref` works before the first commit; it fails on a detached HEAD.
    let branch = git(cwd, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty());
    Ok(Repo {
        top: PathBuf::from(top),
        common_dir,
        branch,
    })
}

/// Git accepts normal Windows drive and UNC paths, not canonicalize's verbatim
/// spellings. Preserve native path bytes and leave device/volume paths alone.
pub(crate) fn plain_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return path;
        };
        let mut plain = match prefix.kind() {
            Prefix::VerbatimDisk(drive) => PathBuf::from(format!("{}:", char::from(drive))),
            Prefix::VerbatimUNC(server, share) => {
                let mut root = std::ffi::OsString::from(r"\\");
                root.push(server);
                root.push(r"\");
                root.push(share);
                PathBuf::from(root)
            }
            _ => return path,
        };
        plain.push(components.as_path());
        plain
    }
    #[cfg(not(windows))]
    {
        path
    }
}

pub(crate) fn git(cwd: &Path, args: &[&str]) -> Result<String, Refusal> {
    let mut command = Command::new("git");
    command.args(args).current_dir(cwd);
    let out = adlc_evidence::git_output(&mut command, &[])
        .map_err(|e| no_repo(cwd, &format!("cannot run git: {e}")))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(no_repo(cwd, why.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Like `git`, retain the caller's git environment, with stdin and raw exit status.
pub(crate) fn git_input(cwd: &Path, args: &[&str], input: &[u8]) -> Result<Output, Refusal> {
    if adlc_evidence::git_deadline().is_some() {
        let mut command = Command::new("git");
        command.args(args).current_dir(cwd);
        return adlc_evidence::git_output(&mut command, input)
            .map_err(|e| no_repo(cwd, &format!("cannot run git: {e}")));
    }
    let mut child = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| no_repo(cwd, &format!("cannot run git: {e}")))?;
    let written = child.stdin.take().unwrap().write_all(input);
    let output = child
        .wait_with_output()
        .map_err(|e| no_repo(cwd, &format!("cannot read git's answer: {e}")))?;
    // A failed command may close stdin before reading it.
    if output.status.success() {
        written.map_err(|e| no_repo(cwd, &format!("cannot send paths to git: {e}")))?;
    }
    Ok(output)
}

fn no_repo(cwd: &Path, why: &str) -> Refusal {
    Refusal::new(
        "no-repo",
        format!(
            "{} is not inside a git working tree ({why}).",
            cwd.display()
        ),
        "Run adlc-next inside a git repository, or install git and put it on PATH, then repeat the request.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{temp_dir, temp_repo};

    #[test]
    fn discover_finds_top_common_dir_and_branch() {
        let repo = temp_repo("git-discover");
        let sub = repo.join("a").join("b");
        std::fs::create_dir_all(&sub).unwrap();
        let found = discover(&sub).unwrap();
        assert_eq!(
            found.top.canonicalize().unwrap(),
            repo.canonicalize().unwrap()
        );
        assert!(found.common_dir.is_absolute(), "{:?}", found.common_dir);
        assert_eq!(
            found.common_dir.canonicalize().unwrap(),
            repo.join(".git").canonicalize().unwrap()
        );
        assert!(
            found.branch.is_some_and(|b| !b.is_empty()),
            "an unborn branch still has a name"
        );
    }

    #[test]
    fn discover_outside_a_repository_is_refused_no_repo() {
        let dir = temp_dir("git-no-repo");
        let outside = std::process::Command::new("git")
            .args(["rev-parse", "--git-dir"])
            .current_dir(&dir)
            .output()
            .unwrap();
        if outside.status.success() {
            // The temporary folder sits inside a repository on this machine.
            return;
        }
        let refusal = discover(&dir).unwrap_err();
        assert_eq!(refusal.code, "no-repo");
        assert!(!refusal.next.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn shared_git_folder_has_no_verbatim_prefix() {
        let path = temp_repo("git-plain-windows-path");
        let repo = discover(&path).unwrap();
        assert!(
            !repo
                .common_dir
                .as_os_str()
                .to_string_lossy()
                .starts_with(r"\\?\")
        );
        let out = std::process::Command::new("git")
            .arg("--git-dir")
            .arg(repo.common_dir)
            .args(["worktree", "list", "--porcelain"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    #[cfg(windows)]
    #[test]
    fn normal_paths_strip_only_drive_and_unc_verbatim_prefixes() {
        for (input, expected) in [
            (r"\\?\C:\sample\.git", r"C:\sample\.git"),
            (
                r"\\?\UNC\host\share\sample\.git",
                r"\\host\share\sample\.git",
            ),
            (
                r"\\?\Volume{synthetic}\sample",
                r"\\?\Volume{synthetic}\sample",
            ),
        ] {
            assert_eq!(plain_path(PathBuf::from(input)), PathBuf::from(expected));
        }
    }
}
