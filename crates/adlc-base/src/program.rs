//! Trusted Git program lookup and the hardened working-tree reader.
use crate::Error;
use crate::git_deadline::git_output;
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(unix)]
fn owner_trusted(user_number: u32, user: u32) -> bool {
    user_number == 0 || user_number == user
}

/// The `admin` group on macOS. Its members can run sudo by default, so its write access is no wider
/// than root's, which is already trusted. Homebrew makes its folders writable by this group.
#[cfg(unix)]
const MACOS_ADMIN_GID: u32 = 80;

/// Only the owner may write, or on macOS also the `admin` group.
#[cfg(unix)]
fn writers_trusted(mode: u32, gid: u32) -> bool {
    let group_trusted = cfg!(target_os = "macos") && gid == MACOS_ADMIN_GID;
    mode & 0o002 == 0 && (mode & 0o020 == 0 || group_trusted)
}

/// On Linux, the user's private group may also write: only the user, or root, can be in it.
#[cfg(unix)]
fn private_group_writer(mode: u32, gid: u32, user: u32) -> bool {
    cfg!(target_os = "linux")
        && mode & 0o002 == 0
        && crate::private_group::private(Path::new("/"), gid, user)
}

/// Whether the trusted lookup accepts write access for the group `gid`: the macOS `admin` group or a Linux user
/// private group. Test fixtures use it to pick a group that the lookup refuses.
pub fn owner_only_group(gid: u32) -> Result<bool, Error> {
    #[cfg(unix)]
    {
        Ok(writers_trusted(0o775, gid) || private_group_writer(0o775, gid, current_uid()?))
    }
    #[cfg(not(unix))]
    {
        let _ = gid;
        Ok(false)
    }
}

#[cfg(all(unix, test))]
mod tests {
    use super::{MACOS_ADMIN_GID, owner_trusted, writers_trusted};

    #[test]
    fn writers_trusted_allows_only_owner_write_or_the_macos_admin_group() {
        let admin_ok = cfg!(target_os = "macos");
        for (mode, gid, trusted) in [
            (0o755, 20, true),
            (0o755, MACOS_ADMIN_GID, true),
            (0o775, MACOS_ADMIN_GID, admin_ok),
            (0o775, 20, false),
            (0o775, 0, false),
            (0o757, 20, false),
            (0o777, MACOS_ADMIN_GID, false),
            (0o757, MACOS_ADMIN_GID, false),
        ] {
            assert_eq!(writers_trusted(mode, gid), trusted, "{mode:o} gid {gid}");
        }
    }

    #[test]
    fn owner_trusted_allows_only_the_current_user_or_root() {
        for (owner, user, trusted) in [
            (501, 501, true),
            (0, 501, true),
            (502, 501, false),
            (501, 0, false),
        ] {
            assert_eq!(
                owner_trusted(owner, user),
                trusted,
                "owner {owner} user {user}"
            );
        }
    }
}

fn repository_top(path: &Path, directory: &str, next: &str) -> Result<PathBuf, Error> {
    path.ancestors()
        .find(|p| p.join(".git").exists())
        .or_else(|| {
            path.ancestors()
                .find(|p| p.join("HEAD").is_file() && p.join("objects").is_dir())
        })
        .map(Path::to_path_buf)
        .ok_or_else(|| Error::new(format!("The {directory} is not inside a git clone."), next))
}

/// Find enclosing checkouts and linked git folders without running an untrusted git.
fn checkout_roots(anchors: &[PathBuf]) -> Result<Vec<PathBuf>, Error> {
    let mut pending = anchors.to_vec();
    let mut visited = std::collections::HashSet::new();
    let mut roots = Vec::new();
    let mut listed = std::collections::HashSet::new();
    while let Some(anchor) = pending.pop() {
        for top in anchor.ancestors() {
            if !visited.insert(top.to_path_buf()) {
                break;
            }
            let link = top.join(".git");
            let link_error = |why| {
                Error::new(
                    format!("Cannot follow the git link at {}: {why}.", link.display()),
                    "Repair the link (git worktree repair from the main checkout for a worktree, git submodule update --init for a submodule), or remove the stale .git entry, then retry.",
                )
            };
            let metadata = match link.symlink_metadata() {
                Ok(metadata) => Some(metadata),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
                Err(e) => return Err(link_error(e.to_string())),
            };
            let has_link = metadata.is_some();
            if has_link || top.join("HEAD").is_file() && top.join("objects").is_dir() {
                roots.push(top.to_path_buf());
            }
            if !has_link {
                continue;
            }
            let real_folder = metadata.is_some_and(|m| m.is_dir());
            let optional_folder_error = |e: &std::io::Error| {
                real_folder
                    && matches!(
                        e.kind(),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::PermissionDenied
                    )
            };
            let gitdir = if link.is_dir() {
                match link.canonicalize() {
                    Ok(folder) => folder,
                    Err(e) if optional_folder_error(&e) => {
                        roots.push(link);
                        continue;
                    }
                    Err(e) => return Err(link_error(e.to_string())),
                }
            } else {
                let text = std::fs::read_to_string(&link).map_err(|e| link_error(e.to_string()))?;
                let target = text
                    .trim_end_matches(['\r', '\n'])
                    .strip_prefix("gitdir: ")
                    .filter(|p| !p.is_empty() && !p.contains(['\r', '\n']))
                    .ok_or_else(|| link_error("expected gitdir: <path>".into()))?;
                top.join(target)
                    .canonicalize()
                    .map_err(|e| link_error(e.to_string()))?
            };
            if !gitdir.is_dir() {
                return Err(link_error("the git folder is not a directory".into()));
            }
            roots.push(gitdir.clone());
            let common_link = gitdir.join("commondir");
            let common_error = |why| {
                Error::new(
                    format!(
                        "Cannot read the shared git folder named in {}: {why}.",
                        common_link.display()
                    ),
                    "Run git worktree repair from the main checkout, or git worktree prune there, then retry.",
                )
            };
            let common = match common_link.symlink_metadata() {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
                Ok(_) => std::fs::read_to_string(&common_link).map(Some),
            };
            let shared = match common {
                Ok(None) => match new_workdir_shared(&gitdir)? {
                    Some(shared) => shared,
                    None => gitdir.clone(),
                },
                // A real folder is already excluded; unreadable links still refuse.
                Err(e) if optional_folder_error(&e) => continue,
                Err(e) => return Err(common_error(e.to_string())),
                Ok(Some(text)) => {
                    let target = text.trim_end_matches(['\r', '\n']);
                    if target.is_empty() || target.contains(['\r', '\n']) {
                        return Err(common_error("expected a folder path".into()));
                    }
                    let shared = gitdir
                        .join(target)
                        .canonicalize()
                        .map_err(|e| common_error(e.to_string()))?;
                    if !shared.is_dir() {
                        return Err(common_error(
                            "the shared git folder is not a directory".into(),
                        ));
                    }
                    shared
                }
            };
            if shared != gitdir {
                roots.push(shared.clone());
            }
            if listed.insert(shared.clone()) {
                roots.extend(linked_worktrees(&shared)?);
            }
            pending.push(shared);
        }
    }
    Ok(roots)
}

/// Find the shared git folder of a git-new-workdir checkout: its `objects`, `refs` or `config` is a link into it.
fn new_workdir_shared(gitdir: &Path) -> Result<Option<PathBuf>, Error> {
    for entry in ["objects", "refs", "config"] {
        let link = gitdir.join(entry);
        let is_link = link
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_symlink());
        if !is_link {
            continue;
        }
        let shared = link
            .canonicalize()
            .ok()
            .and_then(|target| target.parent().map(Path::to_path_buf))
            .filter(|shared| shared.is_dir())
            .ok_or_else(|| {
                Error::new(
                    format!("Cannot follow the shared git link at {}.", link.display()),
                    "Point the link at the main checkout's git folder, or replace the checkout with git worktree add, then retry.",
                )
            })?;
        if shared != gitdir {
            return Ok(Some(shared));
        }
    }
    Ok(None)
}

/// List the checkouts of the linked worktrees in a shared git folder (`worktrees/*/gitdir`).
fn linked_worktrees(shared: &Path) -> Result<Vec<PathBuf>, Error> {
    let folder = shared.join("worktrees");
    let entries = match std::fs::read_dir(&folder) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(Error::new(
                format!(
                    "Cannot list the linked worktrees in {}: {e}.",
                    folder.display()
                ),
                "Make the folder readable by you, or run git worktree prune from the main checkout, then retry.",
            ));
        }
    };
    let mut checkouts = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| {
            Error::new(
                format!(
                    "Cannot list the linked worktrees in {}: {e}.",
                    folder.display()
                ),
                "Make the folder readable by you, or run git worktree prune from the main checkout, then retry.",
            )
        })?;
        let metadata = entry.path().join("gitdir");
        let entry_error = |why: String| {
            Error::new(
                format!(
                    "Cannot read the linked worktree entry at {}: {why}.",
                    metadata.display()
                ),
                "Make the file readable by you, or run git worktree repair or git worktree prune from the main checkout, then retry.",
            )
        };
        if !entry.path().is_dir() {
            continue;
        }
        let text = match std::fs::read_to_string(&metadata) {
            Ok(text) => text,
            // An entry without gitdir names no checkout; git worktree prune removes it.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(entry_error(e.to_string())),
        };
        let target = text.trim_end_matches(['\r', '\n']);
        if target.is_empty() || target.contains(['\r', '\n']) {
            return Err(entry_error("expected the path of a .git file".into()));
        }
        // The checkout is the folder that holds the named .git file.
        let Some(checkout) = entry.path().join(target).parent().map(Path::to_path_buf) else {
            return Err(entry_error("expected the path of a .git file".into()));
        };
        match checkout.canonicalize() {
            Ok(checkout) => checkouts.push(checkout),
            // A pruned worktree: its checkout is gone.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(entry_error(e.to_string())),
        }
    }
    Ok(checkouts)
}

fn inside(path: &Path, root: &Path) -> bool {
    if cfg!(any(target_os = "macos", windows)) {
        let mut parts = path.components();
        root.components().all(|part| {
            parts.next().is_some_and(|p| {
                p.as_os_str().to_string_lossy().to_lowercase()
                    == part.as_os_str().to_string_lossy().to_lowercase()
            })
        })
    } else {
        path.starts_with(root)
    }
}

#[cfg(test)]
mod inside_tests {
    use super::*;

    #[test]
    fn readers_pin_the_platform_null_device() {
        assert_eq!(
            reader_null_keys(true),
            ["core.hooksPath=NUL", "core.attributesFile=NUL"]
        );
        assert_eq!(
            reader_null_keys(false),
            ["core.hooksPath=/dev/null", "core.attributesFile=/dev/null"]
        );
        let trusted = TrustedProgram {
            executable: "git".into(),
            path: std::ffi::OsString::new(),
            top: PathBuf::from("top"),
        };
        let command = base_read_command(Path::new("."), &trusted);
        let args: Vec<_> = command.get_args().collect();
        for key in reader_null_keys(cfg!(windows)) {
            assert!(
                args.windows(2)
                    .any(|pair| pair[0] == "-c" && pair[1] == key.as_str()),
                "{key} missing from {args:?}"
            );
        }
        assert!(
            !args
                .iter()
                .any(|arg| arg.to_string_lossy().contains(null_device(!cfg!(windows)))),
            "{args:?}"
        );
    }

    #[test]
    fn inside_checks_whole_path_components() {
        let root = Path::new(if cfg!(windows) { "C:/a/b" } else { "/a/b" });
        let child = Path::new(if cfg!(windows) { "C:/a/b/c" } else { "/a/b/c" });
        let sibling = Path::new(if cfg!(windows) { "C:/a/bc" } else { "/a/bc" });
        let parent = Path::new(if cfg!(windows) { "C:/a" } else { "/a" });
        assert!(inside(child, root));
        assert!(!inside(sibling, root));
        assert!(!inside(parent, root));
    }

    #[test]
    fn inside_uses_platform_case_rules() {
        let root = Path::new(if cfg!(windows) { "C:/a/b" } else { "/a/b" });
        let other_case = Path::new(if cfg!(windows) { "C:/A/B/c" } else { "/A/B/c" });
        assert_eq!(
            inside(other_case, root),
            cfg!(any(target_os = "macos", windows))
        );
    }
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
        // scratch: allow: production code; a probe file that is removed at once.
        let temp = std::env::temp_dir();
        for attempt in 0..16 {
            let stamp = crate::clock::system_now()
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
                    let user_number = file.metadata().map(|metadata| metadata.uid());
                    drop(file);
                    let removed = std::fs::remove_file(&path);
                    return user_number
                        .and_then(|user_number| removed.map(|()| user_number))
                        .map_err(|error| {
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
                || !writers_trusted(metadata.mode(), metadata.gid())
                    && !sticky_parent
                    && !private_group_writer(metadata.mode(), metadata.gid(), user)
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

#[derive(Clone)]
pub struct TrustedProgram {
    pub executable: PathBuf,
    pub path: std::ffi::OsString,
    pub top: PathBuf,
}

thread_local! {
    /// A working folder for trusted-program lookups on this thread, when the process
    /// working directory is not the folder the operation works in (for example the dashboard
    /// server, which can start in a home folder and read several repositories).
    static WORKING_DIRECTORY: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Run `f` with `directory` as the working folder for trusted-program lookups on this thread.
/// Restores the previous working folder, including when `f` unwinds.
pub fn with_working_directory<T>(directory: &Path, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) {
            WORKING_DIRECTORY.with_borrow_mut(|slot| *slot = self.0.take());
        }
    }
    let previous = WORKING_DIRECTORY.with_borrow_mut(|slot| slot.replace(directory.to_path_buf()));
    let _restore = Restore(previous);
    f()
}

fn working_directory() -> Option<PathBuf> {
    WORKING_DIRECTORY.with_borrow(Clone::clone)
}

/// The working folder for this lookup: the scoped override, or the process working directory.
pub fn effective_working_directory() -> std::io::Result<PathBuf> {
    working_directory().map_or_else(std::env::current_dir, Ok)
}

/// Resolve an inspection tool outside enclosing checkouts and linked git folders. On Unix, require trusted
/// ownership and write permissions on the file, PATH folder and their ancestors.
pub fn trusted_program(name: &str, repo: &Path) -> Result<TrustedProgram, Error> {
    trusted_program_on_path(
        name,
        repo,
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        false,
        None,
    )
}

pub fn trusted_program_on_path(
    name: &str,
    repo: &Path,
    paths: impl IntoIterator<Item = PathBuf>,
    keep_tools: bool,
    explicit: Option<&Path>,
) -> Result<TrustedProgram, Error> {
    let repo_next = "Use the clone, or a directory inside it, as the repository, then retry.";
    let repo = repo
        .canonicalize()
        .map_err(|_| Error::new("Cannot locate the repository directory.", repo_next))?;
    let cwd_next = "Run from the clone, or from a directory inside it, then retry.";
    let cwd = effective_working_directory()
        .map_err(|_| Error::new("Cannot locate the working directory.", cwd_next))?;
    let cwd = cwd
        .canonicalize()
        .map_err(|_| Error::new("Cannot locate the working directory.", cwd_next))?;
    let roots = checkout_roots(&[repo.clone(), cwd.clone()])?;
    let top = repository_top(&repo, "repository directory", repo_next)?;
    repository_top(&cwd, "working directory", cwd_next)?;
    let excluded = |p: &Path| roots.iter().find(|root| inside(p, root));
    // Resolve each ancestor, so a link inside a checkout is caught however PATH spells it.
    let mut resolved_ancestors = HashMap::new();
    let resolved_inside = |p: &Path, resolved_ancestors: &mut HashMap<PathBuf, Option<PathBuf>>| {
        p.ancestors().find_map(|a| {
            let resolved = resolved_ancestors
                .entry(a.to_path_buf())
                .or_insert_with(|| a.canonicalize().ok())
                .as_ref()?;
            let root = roots.iter().find(|root| inside(resolved, root))?;
            let rest = p.strip_prefix(a).ok()?;
            let shown = if rest.as_os_str().is_empty() {
                resolved.clone()
            } else {
                resolved.join(rest)
            };
            Some((shown, root))
        })
    };
    let checkout_message = |folder: &Path, root: &Path| {
        format!(
            "Skipped {name} in {}: it is inside the checkout at {}.",
            folder.display(),
            root.display()
        )
    };
    let permission_message = |folder: &Path| {
        format!(
            "Skipped untrusted {name} directory or file: {}.",
            folder.display()
        )
    };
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
    let paths: Vec<_> = paths
        .into_iter()
        .filter(|p| p.is_absolute())
        .filter_map(|p| {
            if !keep_tools && p.join(&program_name).symlink_metadata().is_err() {
                return None;
            }
            if !p.is_dir() {
                return None;
            }
            if let Some((shown, root)) = resolved_inside(&p, &mut resolved_ancestors) {
                if p.join(&program_name).symlink_metadata().is_ok() {
                    skipped = Some(checkout_message(&shown, root));
                }
                return None;
            }
            if let Err(folder) = trusted_permissions(&p, user) {
                if p.join(&program_name).symlink_metadata().is_ok() {
                    skipped = Some(permission_message(&folder));
                }
                return None;
            }
            let p = resolved_ancestors.get(&p)?.clone()?;
            if let Some(root) = excluded(&p) {
                if p.join(&program_name).symlink_metadata().is_ok() {
                    skipped = Some(checkout_message(&p, root));
                }
                return None;
            }
            if let Err(folder) = trusted_permissions(&p, user) {
                if p.join(&program_name).symlink_metadata().is_ok() {
                    skipped = Some(permission_message(&folder));
                }
                None
            } else {
                Some(p)
            }
        })
        .collect();
    let path = std::env::join_paths(&paths).map_err(|_| {
        Error::new(
            "Cannot read PATH.",
            format!("Put {name} on an absolute PATH entry outside the repository, then retry."),
        )
    });
    if let Some(explicit) = explicit {
        return Ok(TrustedProgram {
            executable: explicit.to_path_buf(),
            path: path?,
            top,
        });
    }
    let program = paths
        .iter()
        .filter_map(|folder| {
            let program = folder.join(&program_name);
            if let Some(root) = excluded(&program) {
                if program.symlink_metadata().is_ok() {
                    skipped = Some(checkout_message(folder, root));
                }
                return None;
            }
            let program = program.canonicalize().ok()?;
            if let Some(root) = excluded(&program) {
                skipped = Some(checkout_message(program.parent().unwrap_or(&program), root));
                return None;
            }
            if let Err(folder) = trusted_permissions(&program, user) {
                skipped = Some(permission_message(&folder));
                None
            } else {
                Some(program)
            }
        })
        .find(|p| executable(p))
        .ok_or_else(|| {
            Error::new(
                match skipped {
                    Some(reason) => format!("Cannot find a trusted {name} executable. {reason}"),
                    None => format!("Cannot find a trusted {name} executable."),
                },
                format!("Install {name} or put it on an absolute PATH outside the repository. Make the named file and folders owned by you or root, remove group and other write permission, and retry. Writable parent folders must be sticky and owned by you or root. A PATH folder inside the clone, an enclosing clone or the main worktree never counts."),
            )
        })?;
    Ok(TrustedProgram {
        executable: program,
        path: path?,
        top,
    })
}

/// Prefer Git for Windows' matching MSYS verifier, never a clone-configured program.
pub fn bundled_ssh_keygen(repo: &Path, git: &Path) -> Option<TrustedProgram> {
    let bin = git.parent()?;
    let name = bin.file_name()?.to_str()?;
    let mut root = bin.parent()?;
    if name.eq_ignore_ascii_case("bin") {
        if ["mingw64", "mingw32", "usr"].iter().any(|name| {
            root.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|folder| folder.eq_ignore_ascii_case(name))
        }) {
            root = root.parent()?;
        }
    } else if !name.eq_ignore_ascii_case("cmd") {
        return None;
    }
    trusted_program_on_path("ssh-keygen", repo, [root.join("usr/bin")], false, None).ok()
}

// Common restrictions for object reads and filter-safe working-tree readers.
pub fn base_read_command(repo: &Path, trusted: &TrustedProgram) -> Command {
    base_read_command_with(repo, trusted, true)
}

/// Name the null device. On Windows, `/dev/null` is a normal path such as `C:\dev\null`.
pub fn null_device(windows: bool) -> &'static str {
    if windows { "NUL" } else { "/dev/null" }
}

/// Point the reader's hook folder and attributes file at the null device.
fn reader_null_keys(windows: bool) -> [String; 2] {
    let null = null_device(windows);
    [
        format!("core.hooksPath={null}"),
        format!("core.attributesFile={null}"),
    ]
}

pub fn base_read_command_with(repo: &Path, trusted: &TrustedProgram, literal: bool) -> Command {
    let TrustedProgram {
        executable: git,
        path,
        top,
    } = trusted;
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
        .env(
            "GIT_GRAFT_FILE",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0");
    if literal {
        command.arg("--literal-pathspecs");
    }
    let [hooks, attributes] = reader_null_keys(cfg!(windows));
    command.args([
        "-c",
        &format!("safe.directory={}", top.display()),
        "-c",
        "core.fsmonitor=false",
        "-c",
        &hooks,
        "-c",
        &attributes,
        "-c",
        "diff.external=",
        "-c",
        "log.showSignature=false",
        "-c",
        "advice.graftFileDeprecated=false",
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
    command
}

/// A config answer, the stamp of the config files when it was read, and whether it crossed a
/// check boundary since. Inside its read phase the answer holds as it is. After a boundary it
/// holds only while the stamp is the same.
pub struct Kept<T> {
    value: T,
    stamp: Option<ConfigStamp>,
    crossed: bool,
}

impl<T: Clone> Kept<T> {
    pub fn new(value: T, stamp: Option<ConfigStamp>) -> Self {
        Kept {
            value,
            stamp,
            crossed: false,
        }
    }

    /// Whether the answer can outlive a check boundary: it has a stamp.
    pub fn cross(&mut self) -> bool {
        self.crossed = true;
        self.stamp.is_some()
    }

    /// The answer, when it still holds for `repo`.
    pub fn take(&mut self, repo: &Path) -> Option<T> {
        if self.crossed {
            if config_stamp(repo) != self.stamp {
                return None;
            }
            self.crossed = false;
        }
        Some(self.value.clone())
    }
}

/// The state of each config file that git reads for a repository: its path, and its size,
/// change time and file id, or none when it is missing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigStamp(Vec<(PathBuf, Option<FileNote>)>);

/// The size, the change time in nanoseconds and the file id of one config file.
type FileNote = (u64, i128, u64);

/// The change time in nanoseconds and the file id of a file.
#[cfg(unix)]
fn file_id(meta: &std::fs::Metadata) -> Option<(i128, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((
        i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec()),
        meta.ino(),
    ))
}

#[cfg(not(unix))]
fn file_id(_: &std::fs::Metadata) -> Option<(i128, u64)> {
    None
}

/// The stamp of the config files of the repository at `repo`, a checkout top or a git folder
/// (contract §9.2, "Config reads within a request"). `None` when ADLC cannot name each
/// file, or when a file includes another file: then a config answer lasts one read phase.
pub fn config_stamp(repo: &Path) -> Option<ConfigStamp> {
    if cfg!(windows) || std::env::var_os("GIT_CONFIG").is_some() {
        return None;
    }
    let dot = repo.join(".git");
    let git_dir = match std::fs::symlink_metadata(&dot) {
        Ok(meta) if meta.is_dir() => dot,
        Ok(meta) if meta.is_file() => {
            let text = std::fs::read_to_string(&dot).ok()?;
            let target = text.trim_end().strip_prefix("gitdir: ")?;
            repo.join(target)
        }
        Ok(_) => return None,
        Err(_) if repo.join("HEAD").is_file() && repo.join("config").is_file() => {
            repo.to_path_buf()
        }
        Err(_) => return None,
    };
    let common = match std::fs::read_to_string(git_dir.join("commondir")) {
        Ok(text) => git_dir.join(text.trim_end()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => git_dir.clone(),
        Err(_) => return None,
    };
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let xdg = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|home| home.join(".config")));
    let mut files = vec![common.join("config"), git_dir.join("config.worktree")];
    match std::env::var_os("GIT_CONFIG_GLOBAL") {
        Some(global) => files.push(PathBuf::from(global)),
        None => {
            files.extend(home.map(|home| home.join(".gitconfig")));
            files.extend(xdg.map(|xdg| xdg.join("git/config")));
        }
    }
    if std::env::var_os("GIT_CONFIG_NOSYSTEM").is_none() {
        files.push(
            std::env::var_os("GIT_CONFIG_SYSTEM")
                .map_or_else(|| PathBuf::from("/etc/gitconfig"), PathBuf::from),
        );
    }
    let mut stamp = Vec::with_capacity(files.len());
    for file in files {
        let state = match std::fs::metadata(&file) {
            Ok(meta) => {
                let text = std::fs::read(&file).ok()?;
                if text
                    .to_ascii_lowercase()
                    .windows(8)
                    .any(|w| w == b"[include")
                {
                    return None;
                }
                let (changed, id) = file_id(&meta)?;
                Some((meta.len(), changed, id))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        stamp.push((file, state));
    }
    Some(ConfigStamp(stamp))
}

type ReaderScan = (GitReader, CheckoutSettings);

struct ReaderCache {
    depth: usize,
    readers: HashMap<(PathBuf, bool), Kept<ReaderScan>>,
}

thread_local! {
    static READERS: RefCell<ReaderCache> = RefCell::new(ReaderCache {
        depth: 0,
        readers: HashMap::new(),
    });
}

/// Mark the start of a request scope for the reader scan cache.
pub fn request_reads_begin() {
    READERS.with_borrow_mut(|cache| cache.depth += 1);
}

/// Mark the end of a request scope for the reader scan cache.
pub fn request_reads_end() {
    READERS.with_borrow_mut(|cache| {
        cache.depth = cache.depth.saturating_sub(1);
        if cache.depth == 0 {
            cache.readers.clear();
        }
    });
}

/// End the read phase before a check boundary.
pub fn request_reads_boundary() {
    READERS.with_borrow_mut(|cache| {
        cache.readers.retain(|_, kept| kept.cross());
    });
}

fn reader_scan(
    repo: &Path,
    checkout: bool,
    scan: impl FnOnce() -> Result<ReaderScan, Error>,
) -> Result<ReaderScan, Error> {
    let active = READERS.with_borrow(|cache| cache.depth > 0);
    if !active {
        return scan();
    }
    let key = (repo.to_path_buf(), checkout);
    if let Some(kept) = READERS
        .with_borrow_mut(|cache| cache.readers.get_mut(&key).and_then(|kept| kept.take(repo)))
    {
        return Ok(kept);
    }
    let stamp = config_stamp(repo);
    let fresh = scan()?;
    READERS.with_borrow_mut(|cache| {
        cache.readers.insert(key, Kept::new(fresh.clone(), stamp));
    });
    Ok(fresh)
}

/// One trusted lookup and filter/hook scan, reused for working-tree reads of a repository.
#[derive(Clone)]
pub struct GitReader {
    repo: PathBuf,
    trusted: TrustedProgram,
    filters: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    /// Whether git prints commit messages as UTF-8, from the clone's `i18n` keys that the
    /// checkout scan reads. `None` for the plain scan.
    utf8_messages: Option<bool>,
}

/// The settings that [`GitReader::open_with_settings`] reads with its filter scan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckoutSettings {
    /// The person's system or global `core.autocrlf` is true. Clone config does not count.
    pub autocrlf: bool,
    /// The clone's own config sets `core.worktree`. `None` when the scan fell back to the
    /// plain scan, so the caller must read the key itself.
    pub core_worktree: Option<bool>,
    /// The clone's own config turns on `core.sparseCheckout`, as `git config --bool --get`
    /// reads it with the hardened reader. `None` when the scan fell back to the plain scan,
    /// so the caller must read the key itself.
    pub sparse_checkout: Option<bool>,
}

/// How `git config --bool` reads the value `value`: a word or a plain whole number. `None` for
/// any other value, such as a number with a unit, which git reads in its own way.
fn config_bool(value: &[u8]) -> Option<bool> {
    let value = value.to_ascii_lowercase();
    match value.as_slice() {
        b"true" | b"yes" | b"on" => Some(true),
        b"false" | b"no" | b"off" | b"" => Some(false),
        _ => std::str::from_utf8(&value)
            .ok()?
            .parse::<i64>()
            .ok()
            .map(|number| number != 0),
    }
}

impl GitReader {
    pub fn open(repo: &Path) -> Result<Self, Error> {
        Self::open_config(repo, false).map(|(reader, _)| reader)
    }

    /// Batch the filter scan with the system/global checkout preference. Only
    /// this config read sees global settings; file-reading commands stay isolated.
    pub fn open_with_checkout(repo: &Path) -> Result<(Self, bool), Error> {
        Self::open_config(repo, true).map(|(reader, settings)| (reader, settings.autocrlf))
    }

    /// Like [`Self::open_with_checkout`], and also whether the clone sets `core.worktree`.
    /// One git process reads all three.
    pub fn open_with_settings(repo: &Path) -> Result<(Self, CheckoutSettings), Error> {
        Self::open_config(repo, true)
    }

    fn open_config(repo: &Path, checkout: bool) -> Result<(Self, CheckoutSettings), Error> {
        reader_scan(repo, checkout, || Self::scan_config(repo, checkout))
    }

    fn scan_config(repo: &Path, checkout: bool) -> Result<(Self, CheckoutSettings), Error> {
        let trusted = trusted_program("git", repo)?;
        let mut command = base_read_command(repo, &trusted);
        if checkout {
            command.env("GIT_CONFIG_NOSYSTEM", "0");
            for key in [
                "HOME",
                "USERPROFILE",
                "XDG_CONFIG_HOME",
                "GIT_CONFIG_SYSTEM",
                "GIT_CONFIG_GLOBAL",
            ] {
                if let Some(value) = std::env::var_os(key) {
                    command.env(key, value);
                }
            }
        }
        if checkout {
            command.args([
                "config",
                "--includes",
                "--null",
                "--show-scope",
                "--get-regexp",
                "^(filter\\..*\\.(clean|smudge|process|required)|hook\\..*\\.(command|event)|core\\.(autocrlf|worktree|sparsecheckout)|i18n\\.(logoutputencoding|commitencoding))$",
            ]);
        } else {
            command.args([
                "config",
                "--includes",
                "--null",
                "--name-only",
                "--get-regexp",
                "^(filter\\..*\\.(clean|smudge|process|required)|hook\\..*\\.(command|event))$",
            ]);
        }
        let output = git_output(&mut command, &[]).map_err(|e| filter_error(&e.to_string()))?;
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(filter_error(&String::from_utf8_lossy(&output.stderr)));
        }
        let mut drivers = std::collections::BTreeSet::new();
        let mut autocrlf = false;
        let mut core_worktree = false;
        let mut sparse_checkout = Some(false);
        // The last value of each key wins, as for `git config --get`.
        let (mut log_encoding, mut commit_encoding) = (None, None);
        let fields: Vec<_> = output.stdout.split(|b| *b == 0).collect();
        let mut names = Vec::new();
        if checkout {
            for entry in fields[..fields.len().saturating_sub(1)].chunks_exact(2) {
                // Keep multiline or suffix-shaped records on the original
                // NUL-delimited name-only scan rather than infer driver names
                // from ambiguous key/value output.
                let newlines = entry[1].iter().filter(|b| **b == b'\n').count();
                let possible_valueless_key = [
                    b".clean".as_slice(),
                    b".smudge",
                    b".process",
                    b".required",
                    b".command",
                    b".event",
                ]
                .iter()
                .any(|suffix| entry[1].ends_with(suffix));
                if newlines > 1 || (newlines == 1 && possible_valueless_key) {
                    let reader = Self::open(repo)?;
                    let autocrlf = reader.checkout_autocrlf()?;
                    let settings = CheckoutSettings {
                        autocrlf,
                        core_worktree: None,
                        sparse_checkout: None,
                    };
                    return Ok((reader, settings));
                }
                let (name, value) = match entry[1].iter().position(|b| *b == b'\n') {
                    Some(newline) => (&entry[1][..newline], &entry[1][newline + 1..]),
                    None => (entry[1], b"".as_slice()),
                };
                if name == b"core.autocrlf" {
                    if matches!(entry[0], b"system" | b"global") {
                        autocrlf = matches!(
                            value.to_ascii_lowercase().as_slice(),
                            b"true" | b"yes" | b"on" | b"1" | b""
                        );
                    }
                    continue;
                }
                // Only the clone's own config counts, as for the isolated read that
                // `git config --get core.worktree` makes.
                if name == b"core.worktree" {
                    core_worktree |= !matches!(entry[0], b"system" | b"global");
                    continue;
                }
                // Like `core.worktree`, only the clone's own config counts. A key without a
                // value is true.
                if name == b"core.sparsecheckout" {
                    if !matches!(entry[0], b"system" | b"global") {
                        sparse_checkout = if entry[1].contains(&b'\n') {
                            config_bool(value)
                        } else {
                            Some(true)
                        };
                    }
                    continue;
                }
                // The object reader reads these keys without system and global config.
                if name == b"i18n.logoutputencoding" || name == b"i18n.commitencoding" {
                    if !matches!(entry[0], b"system" | b"global") {
                        if name == b"i18n.logoutputencoding" {
                            log_encoding = Some(value);
                        } else {
                            commit_encoding = Some(value);
                        }
                    }
                    continue;
                }
                if matches!(entry[0], b"system" | b"global") {
                    continue;
                }
                names.push(name);
            }
        } else {
            names.extend(fields.into_iter().filter(|name| !name.is_empty()));
        }
        for name in names {
            if let Some(dot) = name.iter().rposition(|b| *b == b'.') {
                drivers.insert(name[..dot].to_vec());
            }
        }
        let mut filters = Vec::new();
        for driver in drivers {
            if driver.starts_with(b"hook.") {
                let mut key = driver;
                key.extend_from_slice(b".enabled");
                filters.push((os_string(&key)?, "false".into()));
                continue;
            }
            for suffix in ["clean", "smudge", "process", "required"] {
                let mut key = driver.clone();
                key.extend_from_slice(format!(".{suffix}").as_bytes());
                filters.push((
                    os_string(&key)?,
                    if suffix == "required" {
                        "false".into()
                    } else {
                        "".into()
                    },
                ));
            }
        }
        // Git's log output falls back to the commit encoding, then to UTF-8.
        let utf8_messages = checkout.then(|| {
            log_encoding.or(commit_encoding).is_none_or(|value| {
                value.eq_ignore_ascii_case(b"utf-8") || value.eq_ignore_ascii_case(b"utf8")
            })
        });
        Ok((
            Self {
                repo: repo.to_path_buf(),
                trusted,
                filters,
                utf8_messages,
            },
            CheckoutSettings {
                autocrlf,
                core_worktree: checkout.then_some(core_worktree),
                sparse_checkout: sparse_checkout.filter(|_| checkout),
            },
        ))
    }

    /// Whether git prints commit messages as UTF-8, as the checkout scan read it. `None` when
    /// this reader did not read it.
    pub fn utf8_messages(&self) -> Option<bool> {
        self.utf8_messages
    }

    /// The filter and hook pins of this reader, as config pairs.
    pub fn filters(&self) -> &[(std::ffi::OsString, std::ffi::OsString)] {
        &self.filters
    }

    pub fn command(&self) -> Command {
        let mut command = base_read_command(&self.repo, &self.trusted);
        append_config(&mut command, &self.filters);
        command
    }

    /// Like [`Self::command`], but without `--literal-pathspecs`, which
    /// `git check-ignore` refuses. That command also refuses every other pathspec
    /// magic, so a path still cannot act as a pattern.
    pub fn check_ignore_command(&self) -> Command {
        let mut command = base_read_command_with(&self.repo, &self.trusted, false);
        append_config(&mut command, &self.filters);
        command
    }
}

pub fn filter_error(stderr: &str) -> Error {
    Error::new(
        format!(
            "Cannot read the clone's filter and hook settings: {}.",
            stderr
                .lines()
                .next()
                .unwrap_or("git config failed")
                .trim_end_matches('.')
        ),
        "Repair the git config file named above so that git config --list succeeds, then retry.",
    )
}

pub fn os_string(bytes: &[u8]) -> Result<std::ffi::OsString, Error> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(std::ffi::OsString::from_vec(bytes.to_vec()))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes.to_vec())
            .map(Into::into)
            .map_err(|_| {
                Error::new(
                    "Cannot read a non-UTF-8 git name.",
                    "Rename the path or config key to UTF-8, then retry.",
                )
            })
    }
}

pub fn append_config(command: &mut Command, entries: &[(std::ffi::OsString, std::ffi::OsString)]) {
    let count = command
        .get_envs()
        .find(|(key, _)| *key == "GIT_CONFIG_COUNT")
        .and_then(|(_, value)| value)
        .and_then(|v| v.to_str())
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    for (i, (key, value)) in entries.iter().enumerate() {
        command
            .env(format!("GIT_CONFIG_KEY_{}", count + i), key)
            .env(format!("GIT_CONFIG_VALUE_{}", count + i), value);
    }
    command.env("GIT_CONFIG_COUNT", (count + entries.len()).to_string());
}

/// Build a trusted command for object and ref reads, without executing git.
///
/// Use for rev-parse, merge-base, cat-file without --filters/--textconv, ls-tree,
/// ls-files, config and for-each-ref: these never run filter programs and need no
/// filter scan. User/system config and environment overrides are disabled, as are
/// hook files, fsmonitor, external diff and signature display. The safe.directory
/// setting names only the canonical clone. Permission checks are Unix-only.
///
/// Commands that read working-tree content (status, working-tree diff and
/// hash-object on paths) must instead reuse a `GitReader` and its filter blanks
/// and config-defined hook pins. Object and ref reads never trigger those hooks.
pub fn git_read_command(repo: &Path) -> Result<Command, Error> {
    Ok(base_read_command(repo, &trusted_program("git", repo)?))
}

fn failure(error: impl std::fmt::Display) -> Error {
    Error::new(
        format!("Cannot compare a flagged path: {error}."),
        "Make the path and indexed blob readable, then retry.",
    )
}

impl GitReader {
    /// Read only the person's system/global line-ending preference, not clone config.
    pub fn checkout_autocrlf(&self) -> Result<bool, Error> {
        read_autocrlf(|| Ok(self.command()))
    }
}

fn read_autocrlf(command: impl Fn() -> Result<Command, Error>) -> Result<bool, Error> {
    let mut value = false;
    for scope in ["--system", "--global"] {
        let mut command = command()?;
        command.env("GIT_CONFIG_NOSYSTEM", "0");
        for key in [
            "HOME",
            "USERPROFILE",
            "XDG_CONFIG_HOME",
            "GIT_CONFIG_SYSTEM",
            "GIT_CONFIG_GLOBAL",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        let output = git_output(
            command.args(["config", scope, "--includes", "--get", "core.autocrlf"]),
            &[],
        )
        .map_err(failure)?;
        if output.status.success() {
            value = matches!(
                output.stdout.to_ascii_lowercase().as_slice(),
                b"true\n" | b"yes\n" | b"on\n" | b"1\n" | b"\n"
            );
        }
    }
    Ok(value)
}

impl GitReader {
    /// A byte comparison only; never ask git to convert a checkout file.
    pub fn flagged_matches_index(
        &self,
        top: &Path,
        path: &[u8],
        mode: &str,
        oid: &str,
        autocrlf: bool,
    ) -> Result<bool, Error> {
        compare_index(top, path, mode, oid, autocrlf, self.command())
    }
}

fn compare_index(
    top: &Path,
    path: &[u8],
    mode: &str,
    oid: &str,
    autocrlf: bool,
    mut command: Command,
) -> Result<bool, Error> {
    #[cfg(unix)]
    let name = {
        use std::os::unix::ffi::OsStrExt;
        std::ffi::OsStr::from_bytes(path)
    };
    #[cfg(not(unix))]
    let name = std::ffi::OsStr::new(std::str::from_utf8(path).map_err(failure)?);
    let relative = Path::new(name);
    let normal = |part| matches!(part, std::path::Component::Normal(name) if !name.eq_ignore_ascii_case(".git"));
    if !relative.components().all(normal) {
        return Err(failure("invalid index path; repair the clone"));
    }
    let disk = top.join(relative);
    let metadata = match std::fs::symlink_metadata(&disk) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(failure(e)),
    };
    if mode == "160000" {
        // An uninitialized gitlink folder has no HEAD; callers check its files.
        if !metadata.is_dir() || !disk.join(".git").exists() {
            return Ok(metadata.is_dir());
        }
        let output = git_output(
            command
                .current_dir(&disk)
                .args(["rev-parse", "--verify", "--end-of-options", "HEAD"]),
            &[],
        )
        .map_err(failure)?;
        return Ok(output.status.success() && output.stdout.trim_ascii_end() == oid.as_bytes());
    }
    let content = match mode {
        "100644" | "100755" if metadata.is_file() => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if (metadata.permissions().mode() & 0o100 != 0) != (mode == "100755") {
                    return Ok(false);
                }
            }
            std::fs::read(disk).map_err(failure)?
        }
        "120000" if metadata.is_symlink() => std::fs::read_link(disk)
            .map_err(failure)?
            .as_os_str()
            .as_encoded_bytes()
            .to_vec(),
        "120000" if cfg!(windows) && metadata.is_file() => std::fs::read(disk).map_err(failure)?,
        _ => return Ok(false),
    };
    let output = git_output(command.args(["cat-file", "blob", oid]), &[]).map_err(failure)?;
    if !output.status.success() {
        return Err(failure(String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(content == output.stdout
        || (autocrlf && mode != "120000" && crlf_checkout(&output.stdout, &content)))
}

/// Report whether `new` is the `core.autocrlf=true` checkout of blob `old`.
///
/// Git does not convert a blob that already holds a CR, so such a blob never matches a converted file.
pub fn crlf_checkout(old: &[u8], new: &[u8]) -> bool {
    !old.contains(&0)
        && !old.contains(&b'\r')
        && !new.contains(&0)
        && old
            .iter()
            .flat_map(|byte| [b'\r', *byte].into_iter().skip(usize::from(*byte != b'\n')))
            .eq(new.iter().copied())
}

/// Lists untracked changes without clone-local excludes. An untracked ignore
/// file is itself a change, including when its own rules hide it.
pub fn untracked(repo: &Path) -> Result<Vec<String>, Error> {
    GitReader::open(repo)?.untracked()
}

/// A command-line exclude that lists every ignore file that `.gitignore` rules hide. Command-line
/// rules come before the `.gitignore` files, and git matches the name in any case here.
pub const KEEP_IGNORE_FILES: &str = "--exclude=!.[gG][iI][tT][iI][gG][nN][oO][rR][eE]";

/// Whether `path` is inside a folder named `.gitignore`, in any case.
fn in_ignore_named_folder(path: &str) -> bool {
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    parts
        .iter()
        .any(|part| part.eq_ignore_ascii_case(".gitignore"))
}

impl GitReader {
    /// The untracked paths that committed `.gitignore` rules do not hide, and every untracked
    /// `.gitignore` file outside a hidden folder, also one that its own rules hide.
    ///
    /// One `ls-files --others` reads both: a command-line rule keeps each ignore file. That rule
    /// would also open a hidden folder named `.gitignore`. When the listing has a path inside
    /// such a folder, two listings read the paths as before: the visible paths, and the hidden
    /// paths with each hidden folder as one entry.
    pub fn untracked(&self) -> Result<Vec<String>, Error> {
        let one = self.untracked_listing(Some(KEEP_IGNORE_FILES))?;
        self.untracked_after_one(one)
    }

    /// Completes the untracked paths from `one`, the listing with [`KEEP_IGNORE_FILES`]. When
    /// that listing has a path inside a folder named `.gitignore`, two more listings read the
    /// visible and hidden paths as [`Self::untracked`] describes.
    pub fn untracked_after_one(&self, one: Vec<String>) -> Result<Vec<String>, Error> {
        if !one.iter().any(|path| in_ignore_named_folder(path)) {
            return Ok(one);
        }
        let mut paths = self.untracked_listing(None)?;
        paths.extend(self.untracked_listing(Some("--ignored"))?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    /// One `ls-files --others` with `form`: the ignore-file rule, `--ignored` for the hidden
    /// ignore files, or none for the visible paths.
    fn untracked_listing(&self, form: Option<&str>) -> Result<Vec<String>, Error> {
        let ignored = form == Some("--ignored");
        let list = || -> Result<Vec<String>, Error> {
            let mut command = self.command();
            command.args([
                "-c",
                if cfg!(windows) {
                    "core.excludesFile=NUL"
                } else {
                    "core.excludesFile=/dev/null"
                },
                "-c",
                "core.ignoreCase=false",
                "ls-files",
                "--others",
                "-z",
                "--exclude-per-directory=.gitignore",
            ]);
            match form {
                // Git does not read ignore rules inside an ignored directory.
                // Collapse it instead of walking generated trees for ignore files.
                Some("--ignored") => {
                    command.args(["--ignored", "--directory"]);
                }
                Some(rule) => {
                    command.arg(rule);
                }
                None => {}
            }
            let out = git_output(&mut command, &[]).map_err(|e| {
                Error::new(
                    format!("Cannot run git: {e}."),
                    "Check that git is installed and the repository is writable, then retry.",
                )
            })?;
            if !out.status.success() {
                return Err(Error::new(
                    "Cannot list untracked files.",
                    "Repair the index and ignore files, then retry done.",
                ));
            }
            untracked_paths(&out.stdout, ignored)
        };
        let mut paths = list()?;
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

pub fn untracked_paths(bytes: &[u8], ignored: bool) -> Result<Vec<String>, Error> {
    bytes
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .filter(|p| {
            !ignored
                || p.rsplit(|b| *b == b'/')
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(b".gitignore"))
        })
        .map(|p| {
            std::str::from_utf8(p).map(str::to_owned).map_err(|_| {
                Error::new(
                    "Cannot safely list a non-UTF-8 untracked path.",
                    "Rename or remove the path, then retry.",
                )
            })
        })
        .collect()
}
