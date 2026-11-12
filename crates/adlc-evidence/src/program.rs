//! Resolve inspection tools without using executables from the change.
use crate::Error;
use std::{
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(unix)]
fn owner_trusted(uid: u32, user: u32) -> bool {
    uid == 0 || uid == user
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
        .find(|p| p.join(".git").exists())
        .or_else(|| {
            path.ancestors()
                .find(|p| p.join("HEAD").is_file() && p.join("objects").is_dir())
        })
        .map(Path::to_path_buf)
        .ok_or_else(|| Error::new(format!("The {directory} is not inside a git clone."), next))
}

#[cfg(unix)]
fn current_uid() -> Result<u32, Error> {
    use std::{
        fs::OpenOptions,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        sync::OnceLock,
    };
    static UID: OnceLock<Result<u32, String>> = OnceLock::new();
    UID.get_or_init(|| {
        let temp = std::env::temp_dir();
        for attempt in 0..16 {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = temp.join(format!("adlc-uid-{}-{stamp}-{attempt}", std::process::id()));
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => {
                    let uid = file.metadata().map(|metadata| metadata.uid());
                    drop(file);
                    let removed = std::fs::remove_file(&path);
                    return uid.and_then(|uid| removed.map(|()| uid)).map_err(|error| {
                        format!(
                            "Cannot determine the current user in {}: {error}.",
                            temp.display()
                        )
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!(
                        "Cannot determine the current user in {}: {error}.",
                        temp.display()
                    ));
                }
            }
        }
        Err(format!(
            "Cannot create a unique user-check file in {}.",
            temp.display()
        ))
    })
    .clone()
    .map_err(|message| {
        Error::new(
            message,
            "Set TMPDIR to a writable temporary directory and retry.",
        )
    })
}

fn trusted_permissions(path: &Path, user: u32) -> Result<(), PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        for (index, part) in path.ancestors().enumerate() {
            let metadata = part.metadata().map_err(|_| part.to_path_buf())?;
            let sticky_parent = index > 0 && metadata.is_dir() && metadata.mode() & 0o1000 != 0;
            if !owner_trusted(metadata.uid(), user)
                || metadata.mode() & 0o022 != 0 && !sticky_parent
            {
                return Err(part.to_path_buf());
            }
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = user;
        path.exists()
            .then_some(())
            .ok_or_else(|| path.to_path_buf())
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

pub(crate) struct TrustedProgram {
    pub(crate) executable: PathBuf,
    path: std::ffi::OsString,
    top: PathBuf,
}

/// Resolve an inspection tool outside both checkouts. On Unix, require trusted
/// ownership and write permissions on the file, PATH folder and their ancestors.
pub(crate) fn trusted_program(name: &str, repo: &Path) -> Result<TrustedProgram, Error> {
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
    let program_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.into()
    };
    #[cfg(unix)]
    let user = current_uid()?;
    #[cfg(not(unix))]
    let user = 0;
    let mut skipped = None;
    let paths: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute() && outside(p))
        .filter_map(|p| {
            if let Err(folder) = trusted_permissions(&p, user) {
                if p.join(&program_name).symlink_metadata().is_ok() {
                    skipped = Some(folder);
                }
                return None;
            }
            let p = p.canonicalize().ok()?;
            if !outside(&p) {
                return None;
            }
            if let Err(folder) = trusted_permissions(&p, user) {
                if p.join(&program_name).symlink_metadata().is_ok() {
                    skipped = Some(folder);
                }
                None
            } else {
                Some(p)
            }
        })
        .collect();
    let program = paths
        .iter()
        .filter_map(|folder| {
            let program = folder.join(&program_name).canonicalize().ok()?;
            if let Err(folder) = trusted_permissions(&program, user) {
                skipped = Some(folder);
                None
            } else {
                Some(program)
            }
        })
        .find(|p| outside(p) && executable(p))
        .ok_or_else(|| {
            Error::new(
                match skipped {
                    Some(folder) => format!(
                        "Cannot find a trusted {name} executable. Skipped untrusted {name} directory or file: {}.",
                        folder.display()
                    ),
                    None => format!("Cannot find a trusted {name} executable."),
                },
                format!("Install {name} or put it on an absolute PATH outside the repository. Make the named file and folders owned by you or root, remove group and other write permission, and retry. Writable parent folders must be sticky and owned by you or root."),
            )
        })?;
    let path = std::env::join_paths(paths).map_err(|_| {
        Error::new(
            "Cannot read PATH.",
            format!("Put {name} on an absolute PATH entry outside the repository, then retry."),
        )
    })?;
    Ok(TrustedProgram {
        executable: program,
        path,
        top,
    })
}

/// Git command for object inspection. User/system config and environment overrides
/// are disabled. Clone config is still read, but readers do not run hooks,
/// fsmonitor, filters, external diff or signature programs. The safe.directory
/// setting names only the canonical clone. Permission checks are Unix-only.
pub fn git_read_command(repo: &Path) -> Result<Command, Error> {
    let TrustedProgram {
        executable: git,
        path,
        top,
    } = trusted_program("git", repo)?;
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
