//! Resolve inspection tools without using executables from the change.
use crate::Error;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(all(unix, test))]
fn owner_trusted(_uid: u32, _user: u32) -> bool {
    false
}

#[cfg(all(unix, test))]
mod tests {
    use super::owner_trusted;

    #[test]
    fn owner_trusted_accepts_current_user() {
        assert!(owner_trusted(501, 501));
    }

    #[test]
    fn owner_trusted_accepts_root() {
        assert!(owner_trusted(0, 501));
    }

    #[test]
    fn owner_trusted_rejects_other_users() {
        assert!(!owner_trusted(502, 501));
        assert!(!owner_trusted(501, 0));
    }
}

fn repository_top(path: &Path, directory: &str, next: &str) -> Result<PathBuf, Error> {
    let path = path
        .canonicalize()
        .map_err(|_| Error::new(format!("Cannot locate the {directory}."), next))?;
    path.ancestors()
        .find(|p| p.join(".git").exists() || p.join("HEAD").is_file() && p.join("objects").is_dir())
        .map(Path::to_path_buf)
        .ok_or_else(|| Error::new(format!("The {directory} is not inside a git clone."), next))
}

fn trusted_permissions(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|metadata| metadata.permissions().mode() & 0o022 == 0)
    }
    #[cfg(not(unix))]
    {
        path.exists()
    }
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Git command for object inspection. User/system config and environment overrides
/// are disabled. Clone config is still read, but readers do not run hooks,
/// fsmonitor, filters, external diff or signature programs. The safe.directory
/// setting names only the canonical clone.
/// On Unix, write-bit checks cover PATH folders, resolved git files and their
/// real parent folders, but not ownership. On non-Unix, permission checks only
/// test existence.
pub fn git_read_command(repo: &Path) -> Result<Command, Error> {
    let top = repository_top(
        repo,
        "repository directory",
        "Use the clone, or a directory inside it, as the repository, then retry.",
    )?;
    let cwd_next = "Run from the clone, or from a directory inside it, then retry.";
    let cwd = std::env::current_dir()
        .map_err(|_| Error::new("Cannot locate the working directory.", cwd_next))?;
    let cwd_top = repository_top(&cwd, "working directory", cwd_next)?;
    let outside = |p: &Path| !p.starts_with(&top) && !p.starts_with(&cwd_top);
    let git_name = if cfg!(windows) { "git.exe" } else { "git" };
    let mut skipped = None;
    let paths: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute() && outside(p))
        .filter_map(|p| p.canonicalize().ok())
        .filter(|p| outside(p))
        .filter(|p| {
            if trusted_permissions(p) {
                true
            } else {
                if p.join(git_name).symlink_metadata().is_ok() {
                    skipped = Some(p.clone());
                }
                false
            }
        })
        .collect();
    let git = paths
        .iter()
        .filter_map(|folder| {
            let git = folder.join(git_name).canonicalize().ok()?;
            let real_folder = git.parent()?;
            if trusted_permissions(real_folder) && trusted_permissions(&git) {
                Some(git)
            } else {
                skipped = Some(real_folder.to_path_buf());
                None
            }
        })
        .find(|p| outside(p) && executable(p))
        .ok_or_else(|| {
            Error::new(
                match skipped {
                    Some(folder) => format!(
                        "Cannot find a trusted git executable. Skipped untrusted git directory: {}.",
                        folder.display()
                    ),
                    None => "Cannot find a trusted git executable.".into(),
                },
                "Install git or put git and its directory on PATH outside the repository without group or other write permission, then retry.",
            )
        })?;
    let path = std::env::join_paths(paths).map_err(|_| {
        Error::new(
            "Cannot read PATH.",
            "Put git on an absolute PATH entry outside the repository, then retry.",
        )
    })?;
    let mut command = Command::new(git);
    command
        .current_dir(repo)
        .env_clear()
        .env("PATH", path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--literal-pathspecs",
            "-c",
            &format!("safe.directory={}", top.display()),
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.attributesFile=/dev/null",
            "-c",
            "diff.external=",
            "-c",
            "log.showSignature=false",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
            "-c",
            "protocol.allow=never",
        ]);
    if let Some(trace) = std::env::var_os("GIT_TRACE2_EVENT") {
        command.env("GIT_TRACE2_EVENT", trace);
    }
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        command.env("SystemRoot", root);
    }
    Ok(command)
}
