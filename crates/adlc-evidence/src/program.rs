//! Resolve inspection tools without using executables from the change.
use crate::Error;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn repository_top(path: &Path) -> Result<PathBuf, Error> {
    let path = path.canonicalize().map_err(|_| {
        Error::new(
            "Cannot locate the repository directory.",
            "Run verify from an existing clone directory, then retry.",
        )
    })?;
    Ok(path
        .ancestors()
        .find(|p| p.join(".git").exists() || p.join("HEAD").is_file() && p.join("objects").is_dir())
        .unwrap_or(&path)
        .into())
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

/// Clean git command for object inspection. Clone-local config is still read,
/// but executable hooks, filters and diff programs are not invoked by readers.
/// User/system config and environment overrides are disabled.
pub fn git_read_command(repo: &Path) -> Result<Command, Error> {
    let top = repository_top(repo)?;
    let cwd_top = std::env::current_dir()
        .ok()
        .and_then(|p| repository_top(&p).ok());
    let outside =
        |p: &Path| !p.starts_with(&top) && cwd_top.as_ref().is_none_or(|root| !p.starts_with(root));
    let paths: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute() && outside(p))
        .filter_map(|p| p.canonicalize().ok())
        .filter(|p| outside(p))
        .collect();
    let git = paths
        .iter()
        .filter_map(|p| {
            p.join(if cfg!(windows) { "git.exe" } else { "git" })
                .canonicalize()
                .ok()
        })
        .find(|p| outside(p) && executable(p))
        .ok_or_else(|| {
            Error::new(
                "Cannot find a trusted git executable.",
                "Install git or put its directory on PATH outside the repository, then retry.",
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
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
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
