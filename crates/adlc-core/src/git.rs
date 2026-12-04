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
///
/// The top folder is the nearest folder with a `.git` entry. A `core.worktree` in clone
/// config does not move it. Git comes from the trusted lookup and runs with clone
/// programs turned off.
pub fn discover(cwd: &Path) -> Result<Repo, Refusal> {
    let here = cwd
        .canonicalize()
        .map_err(|e| no_repo(cwd, &format!("cannot resolve the folder: {e}")))?;
    let Some(top) = here.ancestors().find(|p| p.join(".git").exists()) else {
        return Err(no_repo(cwd, "no folder above it holds a .git entry"));
    };
    if here.strip_prefix(top).is_ok_and(|rest| {
        rest.components().next() == Some(std::path::Component::Normal(".git".as_ref()))
    }) {
        return Err(no_repo(cwd, "it is inside the git folder"));
    }
    let top = plain_path(top.to_path_buf());
    let out = trusted(
        &top,
        cwd,
        &["rev-parse", "--show-toplevel", "--git-common-dir"],
    )?;
    let mut lines = out.lines();
    let (Some(shown), Some(common)) = (lines.next(), lines.next()) else {
        return Err(no_repo(cwd, "git printed an unexpected answer"));
    };
    // `GIT_WORK_TREE` pins the top, so git must report the same folder.
    if Path::new(shown).canonicalize().ok() != top.canonicalize().ok() {
        return Err(no_repo(cwd, "git reported a different top folder"));
    }
    // The shared git folder may be relative to where git ran.
    // Capture a stable path before a step can move the caller's directory.
    let common_dir = plain_path(
        top.join(common)
            .canonicalize()
            .map_err(|e| no_repo(cwd, &format!("cannot resolve the shared git folder: {e}")))?,
    );
    // `symbolic-ref` works before the first commit; it fails on a detached HEAD.
    let branch = trusted(&top, cwd, &["symbolic-ref", "--short", "-q", "HEAD"])
        .ok()
        .map(|b| b.trim().to_string())
        .filter(|b| !b.is_empty());
    Ok(Repo {
        top,
        common_dir,
        branch,
    })
}

/// Run trusted git at `top`. `GIT_WORK_TREE` names the top, so clone config cannot
/// redirect the working tree.
fn trusted(top: &Path, cwd: &Path, args: &[&str]) -> Result<String, Refusal> {
    let mut command = adlc_evidence::git_read_command(top).map_err(|e| {
        Refusal::new(
            "no-repo",
            format!("{} has no trusted git: {}", cwd.display(), e.message),
            e.next,
        )
    })?;
    command
        .env("GIT_WORK_TREE", top)
        .args(args)
        .stdin(Stdio::null());
    let out = adlc_evidence::git_output(&mut command, &[])
        .map_err(|e| no_repo(cwd, &format!("cannot run git: {e}")))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(no_repo(cwd, why.trim()));
    }
    String::from_utf8(out.stdout).map_err(|_| no_repo(cwd, "git printed a non-UTF-8 path"))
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
        let outside = adlc_conformance::test_env::git()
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

    /// A `git` on PATH inside the checkout, a clone-set `core.worktree` and a clone
    /// fsmonitor neither run nor move the top folder.
    #[cfg(unix)]
    #[test]
    fn discover_ignores_planted_git_and_clone_worktree() {
        use std::os::unix::fs::PermissionsExt;
        let name = "git::tests::discover_ignores_planted_git_and_clone_worktree";
        if let Some(top) = std::env::var_os("ADLC_DISCOVER_PLANTED") {
            let top = PathBuf::from(top);
            let found = discover(&top.join("sub")).unwrap();
            assert_eq!(found.top, top.canonicalize().unwrap());
            assert_eq!(found.common_dir, top.join(".git").canonicalize().unwrap());
            assert_eq!(found.branch.as_deref(), Some("master"));
            assert!(!top.join("planted-git-ran").exists());
            assert!(!top.join("fsmonitor-ran").exists());
            return;
        }
        let repo = temp_repo("git-discover-planted");
        let decoy = temp_dir("git-discover-decoy");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        std::fs::create_dir_all(repo.join("bin")).unwrap();
        for (file, marker) in [
            ("bin/git", "planted-git-ran"),
            ("fsmonitor", "fsmonitor-ran"),
        ] {
            let path = repo.join(file);
            std::fs::write(
                &path,
                format!("#!/bin/sh\n: > '{}'\n", repo.join(marker).display()),
            )
            .unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for (key, value) in [
            ("core.worktree", decoy.to_str().unwrap()),
            ("core.fsmonitor", repo.join("fsmonitor").to_str().unwrap()),
        ] {
            let status = adlc_conformance::test_env::git()
                .args(["config", "--local", key, value])
                .current_dir(&repo)
                .status()
                .unwrap();
            assert!(status.success());
        }
        let path = std::env::join_paths(
            std::iter::once(repo.join("bin"))
                .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--nocapture"])
            .current_dir(repo.join("sub"))
            .env("ADLC_DISCOVER_PLANTED", &repo)
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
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
        let out = adlc_conformance::test_env::git()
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
