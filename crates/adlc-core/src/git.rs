//! Finding the repository, its shared git folder and the current branch.

use crate::refusal::Refusal;
use std::path::{Path, PathBuf};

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
pub fn discover(_cwd: &Path) -> Result<Repo, Refusal> {
    unimplemented!("git")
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
}
