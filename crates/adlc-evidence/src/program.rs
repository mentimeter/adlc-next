//! Resolve inspection tools without using executables from the change.
use crate::Error;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
};

#[cfg(unix)]
fn owner_trusted(uid: u32, user: u32) -> bool {
    uid == 0 || uid == user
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
pub(crate) struct TrustedProgram {
    pub(crate) executable: PathBuf,
    path: std::ffi::OsString,
    top: PathBuf,
}

/// Resolve an inspection tool outside enclosing checkouts and linked git folders. On Unix, require trusted
/// ownership and write permissions on the file, PATH folder and their ancestors.
pub(crate) fn trusted_program(name: &str, repo: &Path) -> Result<TrustedProgram, Error> {
    trusted_program_on_path(
        name,
        repo,
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        false,
        None,
    )
}

fn trusted_program_on_path(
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
    let cwd = std::env::current_dir()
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
#[cfg(any(not(unix), test))]
pub(crate) fn bundled_ssh_keygen(repo: &Path, git: &Path) -> Option<TrustedProgram> {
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
fn base_read_command(repo: &Path, trusted: &TrustedProgram) -> Command {
    base_read_command_with(repo, trusted, true)
}

/// Name the null device. On Windows, `/dev/null` is a normal path such as `C:\dev\null`.
fn null_device(windows: bool) -> &'static str {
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

fn base_read_command_with(repo: &Path, trusted: &TrustedProgram, literal: bool) -> Command {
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
        crate::memo::reader_scan(repo, checkout, || Self::scan_config(repo, checkout))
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
        let output =
            crate::git_output(&mut command, &[]).map_err(|e| filter_error(&e.to_string()))?;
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
    pub(crate) fn utf8_messages(&self) -> Option<bool> {
        self.utf8_messages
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

fn filter_error(stderr: &str) -> Error {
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

fn os_string(bytes: &[u8]) -> Result<std::ffi::OsString, Error> {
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

fn append_config(command: &mut Command, entries: &[(std::ffi::OsString, std::ffi::OsString)]) {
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

/// Config keys that local evidence writes take from every config scope: identity, signing and
/// config-defined hooks. Git matches the lowercase section and key, and the subsection as written.
const WRITE_KEYS: &str = "^(user\\.(name|email|signingkey|useconfigonly)|author\\.(name|email)|committer\\.(name|email)|gpg\\.(format|program|[^.]+\\.program|ssh\\.defaultkeycommand)|hook\\..*\\.(command|event))$";

/// Environment that identity and the person's signing program need. Everything else is cleared.
const WRITE_ENV: &[&str] = &[
    "HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "TMPDIR",
    "TEMP",
    "TMP",
    "GNUPGHOME",
    "GPG_AGENT_INFO",
    "GPG_TTY",
    "SSH_AUTH_SOCK",
    "TERM",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "EMAIL",
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_DATE",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_DATE",
];

/// Trusted git for local evidence writes: `hash-object -w`, `mktree`, `commit-tree`, `update-ref`
/// and the other evidence commands that are not object reads or publication.
pub(crate) struct Writer {
    repo: PathBuf,
    trusted: TrustedProgram,
    config: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    /// The first clone-local or worktree signing program key that a signed write refuses.
    clone_program: Option<(String, bool)>,
}

/// A clone-local signing program key runs a program during a signed write. A program path or any
/// `gpg.ssh.defaultKeyCommand` is refused. A bare program name resolves on the filtered PATH.
fn clone_signing_program(
    scope: &[u8],
    name: &[u8],
    value: Option<&[u8]>,
) -> Option<(String, bool)> {
    if !matches!(scope, b"local" | b"worktree") || !name.starts_with(b"gpg.") {
        return None;
    }
    let name = String::from_utf8_lossy(name).into_owned();
    if name == "gpg.ssh.defaultkeycommand" {
        return Some((name, false));
    }
    let program =
        name == "gpg.program" || (name.ends_with(".program") && name.matches('.').count() == 2);
    let path = value.is_some_and(|value| value.iter().any(|b| matches!(b, b'/' | b'\\')));
    (program && path).then_some((name, true))
}

#[cfg(test)]
thread_local! {
    /// How many times this thread read the identity and signing settings for a write.
    pub(crate) static WRITER_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Writer {
    pub(crate) fn new(repo: &Path) -> Result<Self, Error> {
        #[cfg(test)]
        WRITER_READS.set(WRITER_READS.get() + 1);
        let trusted = trusted_program_on_path(
            "git",
            repo,
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
            true,
            None,
        )?;
        let mut command = base_read_command(repo, &trusted);
        command
            .env_remove("GIT_CONFIG_GLOBAL")
            .env_remove("GIT_CONFIG_NOSYSTEM");
        for key in [
            "HOME",
            "USERPROFILE",
            "XDG_CONFIG_HOME",
            "GIT_CONFIG_SYSTEM",
            "GIT_CONFIG_GLOBAL",
            "GIT_CONFIG_NOSYSTEM",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        command.args([
            "config",
            "--includes",
            "--null",
            "--show-scope",
            "--get-regexp",
            WRITE_KEYS,
        ]);
        let output =
            crate::git_output(&mut command, &[]).map_err(|e| write_error(&e.to_string()))?;
        if !output.status.success() && output.status.code() != Some(1) {
            return Err(write_error(&String::from_utf8_lossy(&output.stderr)));
        }
        let fields: Vec<_> = output.stdout.split(|b| *b == 0).collect();
        let mut config = Vec::new();
        let mut hooks = std::collections::BTreeSet::new();
        let mut clone_program = None;
        for entry in fields[..fields.len().saturating_sub(1)].chunks_exact(2) {
            let (name, value) = match entry[1].iter().position(|b| *b == b'\n') {
                Some(newline) => (&entry[1][..newline], Some(&entry[1][newline + 1..])),
                None => (entry[1], None),
            };
            if clone_program.is_none() {
                clone_program = clone_signing_program(entry[0], name, value);
            }
            if name.starts_with(b"hook.") {
                if let Some(dot) = name.iter().rposition(|b| *b == b'.') {
                    let mut key = name[..dot].to_vec();
                    key.extend_from_slice(b".enabled");
                    hooks.insert(key);
                }
                continue;
            }
            let Some(value) = value else {
                continue;
            };
            // Keep every scope in git's order, so clone config still overrides global config.
            config.push((os_string(name)?, os_string(value)?));
        }
        for key in hooks {
            config.push((os_string(&key)?, "false".into()));
        }
        Ok(Self {
            repo: repo.to_path_buf(),
            trusted,
            config,
            clone_program,
        })
    }

    /// Refuse a signed write when clone-local or worktree config names a signing program.
    pub(crate) fn signing_programs(&self) -> Result<(), Error> {
        let Some((key, path)) = &self.clone_program else {
            return Ok(());
        };
        let what = if *path {
            "to a program path"
        } else {
            ", which runs a program"
        };
        Err(Error::new(
            format!(
                "Cannot sign the evidence: this clone's git config sets {key}{}{what}.",
                if *path { " " } else { "" }
            ),
            format!(
                "Move {key} to your global git config (git config --global, optionally under [includeIf \"gitdir:<clone>/\"]) or remove it with `git config --local --unset-all {key}`, then retry."
            ),
        ))
    }

    pub(crate) fn command(&self) -> Command {
        let mut command = base_read_command(&self.repo, &self.trusted);
        for key in WRITE_ENV {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        append_config(&mut command, &self.config);
        command
    }
}

fn write_error(stderr: &str) -> Error {
    Error::new(
        format!(
            "Cannot read the identity and signing settings: {}.",
            stderr
                .lines()
                .next()
                .unwrap_or("git config failed")
                .trim_end_matches('.')
        ),
        "Repair the git config file named above so that git config --list succeeds, then retry.",
    )
}

/// Build trusted git for local evidence writes. It runs no clone hooks and no program from the
/// clone. A signed write refuses a signing program path from clone config. It keeps the person's
/// identity and signing settings from every config scope.
///
/// Inside a request or one local write, the writes share one read of those settings.
pub fn git_write_command(repo: &Path) -> Result<Command, Error> {
    Ok(crate::memo::writer(repo, || Writer::new(repo))?.command())
}

/// Refuse a signed evidence write when clone-local or worktree config names a signing program
/// path or `gpg.ssh.defaultKeyCommand`. A build can write `.git/config`, so the check reads the
/// settings of the write itself: one read for the request's read phase, as
/// [`git_write_command`] shares it. A check boundary reads them again.
pub fn signing_programs(repo: &Path) -> Result<(), Error> {
    crate::memo::writer(repo, || Writer::new(repo))?.signing_programs()
}

/// Resolve the host CLI with the same checkout exclusions as other inspection tools.
/// An explicit absolute executable is used as selected, without a PATH lookup.
pub fn gh_read_command(repo: &Path, explicit: Option<&Path>) -> Result<Command, Error> {
    gh_command(repo, explicit, false)
}

/// Build a gh authentication command with trusted helper directories on PATH.
/// An explicit absolute executable is used as selected, without a PATH lookup.
pub fn gh_auth_command(repo: &Path, explicit: Option<&Path>) -> Result<Command, Error> {
    gh_command(repo, explicit, true)
}

fn gh_command(repo: &Path, explicit: Option<&Path>, keep_tools: bool) -> Result<Command, Error> {
    if explicit.is_some_and(|path| !path.is_absolute()) {
        return Err(Error::new(
            "The gh override is not an absolute path.",
            "Set ADLC_NEXT_GH to an absolute path, then retry.",
        ));
    }
    let trusted = trusted_program_on_path(
        "gh",
        repo,
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
        keep_tools,
        explicit,
    )?;
    let mut command = Command::new(&trusted.executable);
    // An empty Unix PATH searches the current directory, so use a non-directory instead.
    let path = if trusted.path.is_empty() {
        if cfg!(windows) { "NUL" } else { "/dev/null" }.into()
    } else {
        trusted.path
    };
    command.current_dir(repo).env("PATH", path);
    Ok(command)
}

fn publish_base(repo: &Path, trusted: &TrustedProgram) -> (Command, PathBuf) {
    let mut command = Command::new(&trusted.executable);
    command
        .current_dir(repo)
        .env("PATH", &trusted.path)
        .env("GIT_ALLOW_PROTOCOL", "file:git:http:https:ssh")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never")
        // Replace refs, grafts and fsmonitor come from the clone, which a step can write. A
        // replace ref would make git read one commit's tree in place of another's.
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_GRAFT_FILE", null_device(cfg!(windows)))
        .env_remove("GIT_REPLACE_REF_BASE")
        .args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "protocol.ext.allow=never",
            "-c",
            "protocol.fd.allow=never",
            "-c",
            if cfg!(windows) {
                "core.hooksPath=NUL"
            } else {
                "core.hooksPath=/dev/null"
            },
            "-c",
            "push.gpgSign=false",
        ]);
    (command, trusted.executable.clone())
}

/// Match Git's local URL and path rules, including drive paths understood by its shell.
pub fn local_url(url: &str) -> bool {
    if url.starts_with("file://") {
        return true;
    }
    if url.contains("://") {
        return false;
    }
    let Some(colon) = url.find(':') else {
        return true;
    };
    url[..colon].contains('/')
        || colon == 1
            && url.as_bytes()[0].is_ascii_alphabetic()
            && matches!(url.as_bytes().get(2), Some(b'/' | b'\\'))
}

fn local_pack(executable: &Path, pack: &str, hooks: &std::collections::BTreeSet<String>) -> String {
    let path = executable.to_string_lossy();
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.into_owned()
    };
    let path = path.replace('\'', "'\\''");
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let hooks: String = hooks
        .iter()
        .map(|key| format!(" -c '{}=false'", key.replace('\'', "'\\''")))
        .collect();
    format!(
        "'{path}' -c core.hooksPath={null} -c core.alternateRefsCommand= -c receive.denyCurrentBranch=refuse -c receive.autogc=false{hooks} {pack}"
    )
}

fn hook_pin(key: &str) -> Result<Option<String>, Error> {
    let Some((hook, name)) = key.rsplit_once('.') else {
        return Ok(None);
    };
    if !hook
        .get(..5)
        .is_some_and(|section| section.eq_ignore_ascii_case("hook."))
        || !matches!(name.to_ascii_lowercase().as_str(), "command" | "event")
    {
        return Ok(None);
    }
    if hook.contains(['=', '\0']) {
        return Err(Error::new(
            format!("Cannot disable the config-defined hook key {key}."),
            "Rename or remove the hook key so its name contains no equals sign or NUL, then retry publication.",
        ));
    }
    Ok(Some(format!("{hook}.enabled")))
}

fn local_path(url: &str) -> Result<std::ffi::OsString, Error> {
    let Some(rest) = url.strip_prefix("file://") else {
        return Ok(url.into());
    };
    // On Unix, Git ignores the file URL's host. It decodes percent escapes in the path.
    let path = rest.find('/').map_or("", |start| &rest[start..]);
    let mut decoded = Vec::new();
    let mut bytes = path.as_bytes().iter().copied();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            let mut lookahead = bytes.clone();
            if let Some(value) = lookahead.next().and_then(|a| {
                lookahead
                    .next()
                    .and_then(|b| (a as char).to_digit(16).zip((b as char).to_digit(16)))
            }) {
                decoded.push((value.0 * 16 + value.1) as u8);
                bytes = lookahead;
                continue;
            }
        }
        decoded.push(byte);
    }
    #[cfg(windows)]
    {
        let host = rest.split('/').next().unwrap_or("");
        if !host.is_empty() {
            let mut unc = format!("//{host}").into_bytes();
            unc.extend_from_slice(&decoded);
            return os_string(&unc);
        }
    }
    #[cfg(windows)]
    if decoded.first() == Some(&b'/') && decoded.get(2) == Some(&b':') {
        decoded.remove(0);
    }
    os_string(&decoded)
}

#[cfg(all(windows, test))]
mod local_path_tests {
    use super::*;

    #[test]
    fn file_url_host_preserves_unc_destination() {
        assert_eq!(
            local_path("file://localhost/C:/second%20destination.git").unwrap(),
            std::ffi::OsString::from("//localhost/C:/second destination.git")
        );
    }
}

#[cfg(test)]
thread_local! {
    static PUBLICATION_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn publication_keys(repo: &Path, trusted: &TrustedProgram) -> Result<Vec<String>, Error> {
    #[cfg(test)]
    PUBLICATION_SCANS.set(PUBLICATION_SCANS.get() + 1);
    let output = crate::git_output(
        publish_base(repo, trusted).0.args([
            "config",
            "--includes",
            "--list",
            "--show-scope",
            "--null",
            "--name-only",
        ]),
        &[],
    )
    .map_err(|e| {
        Error::new(
            format!("Cannot read publication settings: {e}."),
            "Repair the git configuration, then retry publication.",
        )
    })?;
    if !output.status.success() {
        return Err(Error::new(
            format!(
                "Cannot read publication settings: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
            "Repair the git configuration, then retry publication.",
        ));
    }
    let mut keys = Vec::new();
    let fields: Vec<_> = output.stdout.split(|b| *b == 0).collect();
    for pair in fields.chunks_exact(2) {
        if pair[1].starts_with(b"hook.") && std::str::from_utf8(pair[1]).is_err() {
            return Err(Error::new(
                "Cannot pin a non-UTF-8 publication hook key.",
                "Rename or remove the hook key using UTF-8, then retry publication.",
            ));
        }
        let key = String::from_utf8_lossy(pair[1]).into_owned();
        let section = key.split('.').next().unwrap_or("").to_ascii_lowercase();
        let name = key.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let program = match section.as_str() {
            "credential" => name == "helper",
            "core" => {
                !key[5..].contains('.')
                    && matches!(name.as_str(), "sshcommand" | "gitproxy" | "askpass")
            }
            "remote" => {
                key.matches('.').count() >= 2
                    && matches!(name.as_str(), "uploadpack" | "receivepack" | "vcs")
            }
            _ => false,
        };
        let transport = (section == "http"
            && matches!(
                name.as_str(),
                "sslverify" | "sslcainfo" | "sslcapath" | "proxy" | "curloptresolve"
            ))
            || (section == "remote" && key.matches('.').count() >= 2 && name == "proxy");
        if (program || transport) && matches!(pair[0], b"local" | b"worktree") {
            let reason = if transport {
                "changes TLS or proxy handling for your credentials"
            } else {
                "runs a program"
            };
            return Err(Error::new(
                format!("Cannot publish: this clone's git config sets {key}, which {reason}."),
                format!(
                    "Move {key} to your global git config (git config --global, optionally under [includeIf \"gitdir:<clone>/\"]) or remove it with `git config --local --unset-all {key}`, then retry."
                ),
            ));
        }
        keys.push(key);
    }
    Ok(keys)
}

/// Refuse clone-local program settings before any publication operation.
pub fn publication_programs(repo: &Path) -> Result<(), Error> {
    Publisher::new(repo).map(|_| ())
}

/// Publication keeps the person's config and environment, not clone programs.
pub fn git_publish_command(repo: &Path) -> Result<Command, Error> {
    Ok(Publisher::new(repo)?.command())
}

/// Like [`git_publish_command`], for a command that writes files in a checkout, such as
/// `reset --keep`. Filter drivers from clone or worktree config are blanked, as the working-tree
/// reader blanks them, so a checkout runs no clone program. The global and system attributes
/// files are not read, as the trusted reader reads neither: a written file is then its blob as
/// that reader sees it, on every computer.
pub fn git_checkout_command(repo: &Path) -> Result<Command, Error> {
    let mut config = GitReader::open(repo)?.filters;
    config.push((
        "core.attributesFile".into(),
        null_device(cfg!(windows)).into(),
    ));
    let mut command = git_publish_command(repo)?;
    command.env("GIT_ATTR_NOSYSTEM", "1");
    append_config(&mut command, &config);
    Ok(command)
}

pub(crate) struct Publisher {
    repo: PathBuf,
    trusted: TrustedProgram,
    default_ssh: bool,
    hooks: std::collections::BTreeSet<String>,
    /// The answers of `git remote get-url`, for each argument list. A publisher is a config
    /// snapshot for one read phase ([`crate::memo::publisher`]), and the core writes no
    /// remote config, so the URLs stay true while the publisher lives.
    urls: std::cell::RefCell<std::collections::HashMap<Vec<String>, String>>,
    /// The hook keys of each local destination that [`Self::pack`] scanned. Like `urls`,
    /// they last as long as the publisher. A failed scan is not kept.
    destination_hooks: std::cell::RefCell<std::collections::HashMap<String, Vec<u8>>>,
}

impl Publisher {
    pub(crate) fn new(repo: &Path) -> Result<std::rc::Rc<Self>, Error> {
        crate::memo::publisher(repo, || Self::build(repo))
    }

    fn build(repo: &Path) -> Result<Self, Error> {
        crate::batch::trace(serde_json::json!({"event":"adlc_publisher_build"}));
        let trusted = trusted_program_on_path(
            "git",
            repo,
            std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
            true,
            None,
        )?;
        let keys = publication_keys(repo, &trusted)?;
        let mut hooks = std::collections::BTreeSet::new();
        for key in &keys {
            if let Some(pin) = hook_pin(key)? {
                hooks.insert(pin);
            }
        }
        let default_ssh = std::env::var_os("GIT_SSH_COMMAND").is_none()
            && std::env::var_os("GIT_SSH").is_none()
            && !keys
                .iter()
                .any(|key| key.eq_ignore_ascii_case("core.sshCommand"));
        Ok(Self {
            repo: repo.to_path_buf(),
            trusted,
            default_ssh,
            hooks,
            urls: Default::default(),
            destination_hooks: Default::default(),
        })
    }

    fn command(&self) -> Command {
        let mut command = publish_base(&self.repo, &self.trusted).0;
        for key in &self.hooks {
            command.args(["-c", &format!("{key}=false")]);
        }
        if self.default_ssh {
            command.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
        }
        command
    }

    pub(crate) fn pack(&self, pack: &str, destinations: &str) -> Result<String, Error> {
        let mut hooks = self.hooks.clone();
        for destination in destinations.lines().filter(|url| local_url(url)) {
            let kept = self.destination_hooks.borrow().get(destination).cloned();
            let stdout = match kept {
                Some(stdout) => stdout,
                None => {
                    let mut command = publish_base(&self.repo, &self.trusted).0;
                    command.arg("-C").arg(local_path(destination)?).args([
                        "config",
                        "--includes",
                        "--null",
                        "--name-only",
                        "--get-regexp",
                        "^hook\\..*\\.(command|event)$",
                    ]);
                    let output = crate::git_output(&mut command, &[]);
                    // Missing or invalid destinations still get git's normal transport error.
                    let Ok(output) = output else { continue };
                    // Git exits 1 when no key matches: the destination has no hook keys.
                    if output.status.code() == Some(1) {
                        self.destination_hooks
                            .borrow_mut()
                            .insert(destination.to_string(), Vec::new());
                    }
                    if !output.status.success() {
                        continue;
                    }
                    self.destination_hooks
                        .borrow_mut()
                        .insert(destination.to_string(), output.stdout.clone());
                    output.stdout
                }
            };
            for key in stdout.split(|b| *b == 0).filter(|key| !key.is_empty()) {
                let key = std::str::from_utf8(key).map_err(|_| {
                    Error::new(
                        "Cannot quote a non-UTF-8 destination hook key.",
                        "Rename or remove the hook key using UTF-8, then retry publication.",
                    )
                })?;
                if let Some(pin) = hook_pin(key)? {
                    hooks.insert(pin);
                }
            }
        }
        Ok(local_pack(&self.trusted.executable, pack, &hooks))
    }

    /// Runs git like `text`, but kills and reaps it when `limit` passes.
    /// Returns `Ok(None)` on timeout.
    pub(crate) fn bounded_text(
        &self,
        args: &[&str],
        limit: std::time::Duration,
    ) -> Result<Option<String>, Error> {
        let mut command = self.command();
        command.args(args);
        let deadline = std::time::Instant::now() + limit;
        let output =
            crate::with_git_deadline(Some(deadline), || crate::git_output(&mut command, &[]));
        let output = match output {
            Ok(output) => output,
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Ok(None),
            Err(e) => {
                return Err(Error::new(
                    format!("Cannot run git: {e}."),
                    "Check that git is installed, then retry publication.",
                ));
            }
        };
        if !output.status.success() {
            return Err(Error::new(
                format!(
                    "git {} failed: {}",
                    args.first().copied().unwrap_or(""),
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
                "Fix the git error above, then retry the operation.",
            ));
        }
        Ok(Some(
            String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        ))
    }

    /// Whether the clone has a remote named `origin`, from the remote list of this read
    /// phase ([`crate::reuse_remotes`]).
    pub(crate) fn has_origin(&self) -> Result<bool, Error> {
        Ok(crate::reuse_remotes(&self.repo, || self.text(&["remote"]))?
            .iter()
            .any(|remote| remote == "origin"))
    }

    pub(crate) fn text(&self, args: &[&str]) -> Result<String, Error> {
        if !matches!(args, ["remote", "get-url", ..]) {
            return self.run_text(args);
        }
        let key: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
        if let Some(kept) = self.urls.borrow().get(&key) {
            return Ok(kept.clone());
        }
        let text = self.run_text(args)?;
        self.urls.borrow_mut().insert(key, text.clone());
        Ok(text)
    }

    fn run_text(&self, args: &[&str]) -> Result<String, Error> {
        let mut command = self.command();
        command.args(args);
        let output = if matches!(args.first(), Some(&"remote" | &"symbolic-ref")) {
            crate::git_output(&mut command, &[])
        } else {
            let _refs = crate::git_runs(&command);
            command.output()
        }
        .map_err(|e| {
            Error::new(
                format!("Cannot run git: {e}."),
                "Check that git is installed, then retry publication.",
            )
        })?;
        if !output.status.success() {
            return Err(Error::new(
                format!(
                    "git {} failed: {}",
                    args.first().copied().unwrap_or(""),
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
                "Fix the git error above, then retry the operation.",
            ));
        }
        String::from_utf8(output.stdout)
            .map(|text| text.trim().to_owned())
            .map_err(|e| {
                Error::new(
                    format!("Git returned non-UTF-8 data: {e}."),
                    "Rename the remote or URL to UTF-8, then retry publication.",
                )
            })
    }
}

#[cfg(test)]
mod bundled_tests {
    use super::*;
    use crate::git::fixtures as fixture;

    #[test]
    fn publication_failures_are_not_kept_and_new_requests_recheck_config() {
        let repo = fixture::Repo::new();
        fixture::git(
            &repo.0,
            &["config", "credential.helper", "synthetic-helper"],
        );
        crate::reuse_object_reads(|| {
            assert!(Publisher::new(&repo.0).is_err());
            fixture::git(&repo.0, &["config", "--unset", "credential.helper"]);
            Publisher::new(&repo.0).unwrap();
        });
        fixture::git(
            &repo.0,
            &["config", "credential.helper", "synthetic-helper"],
        );
        crate::reuse_object_reads(|| {
            assert!(Publisher::new(&repo.0).is_err());
        });
        assert!(Publisher::new(&repo.0).is_err());
    }

    /// A publisher keeps the remote URLs and the hook keys of each local destination for one
    /// read phase. Another process's change shows after a check boundary and in a new request.
    #[test]
    fn remote_urls_and_destination_hooks_last_one_read_phase() {
        let repo = fixture::Repo::new();
        let first = fixture::Repo::new();
        let second = fixture::Repo::new();
        let first_url = first.0.to_str().unwrap();
        let second_url = second.0.to_str().unwrap();
        fixture::git(&repo.0, &["remote", "add", "origin", first_url]);
        let urls = ["remote", "get-url", "--push", "--all", "origin"];
        let pack = |publisher: &Publisher| publisher.pack("receive-pack", first_url).unwrap();
        let (kept_url, kept_pack) = crate::reuse_object_reads(|| {
            let publisher = Publisher::new(&repo.0).unwrap();
            let url = publisher.text(&urls).unwrap();
            let packed = pack(&publisher);
            fixture::git(&repo.0, &["remote", "set-url", "origin", second_url]);
            fixture::git(&first.0, &["config", "hook.synthetic.event", "pre-receive"]);
            assert_eq!(publisher.text(&urls).unwrap(), url, "one read phase");
            assert_eq!(pack(&publisher), packed, "one read phase");
            crate::reset_request_reads();
            let publisher = Publisher::new(&repo.0).unwrap();
            assert_eq!(publisher.text(&urls).unwrap(), second_url, "check boundary");
            assert_ne!(pack(&publisher), packed, "check boundary");
            (url, packed)
        });
        assert_eq!(kept_url, first_url);
        fixture::git(&repo.0, &["remote", "set-url", "origin", first_url]);
        fixture::git(&first.0, &["config", "--unset", "hook.synthetic.event"]);
        crate::reuse_object_reads(|| {
            let publisher = Publisher::new(&repo.0).unwrap();
            assert_eq!(publisher.text(&urls).unwrap(), first_url, "new request");
            assert_eq!(pack(&publisher), kept_pack, "new request");
        });
    }

    #[test]
    fn publication_settings_are_read_once_in_one_request_scope() {
        let repo = fixture::Repo::new();
        PUBLICATION_SCANS.set(0);
        crate::reuse_object_reads(|| {
            for _ in 0..3 {
                super::git_publish_command(&repo.0).unwrap();
            }
            assert_eq!(
                PUBLICATION_SCANS.get(),
                1,
                "one request must run config --list once"
            );
        });
        crate::reuse_object_reads(|| {
            super::git_publish_command(&repo.0).unwrap();
        });
        assert_eq!(
            PUBLICATION_SCANS.get(),
            2,
            "a new request must read settings again"
        );
    }

    fn verifier(root: &Path) -> PathBuf {
        let bin = root.join("usr/bin");
        std::fs::create_dir_all(&bin).unwrap();
        let program = bin.join(if cfg!(windows) {
            "ssh-keygen.exe"
        } else {
            "ssh-keygen"
        });
        std::fs::write(&program, "synthetic executable\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        program
    }

    #[test]
    fn bundled_ssh_keygen_supports_git_for_windows_layouts() {
        let repo = fixture::Repo::new();
        let tools = fixture::Repo::empty();
        let root = tools.0.join("Git installation");
        let expected = verifier(&root).canonicalize().unwrap();
        for layout in ["cmd", "bin", "mingw64/bin", "mingw32/bin", "usr/bin"] {
            let git = root.join(layout).join("git.exe");
            assert_eq!(
                bundled_ssh_keygen(&repo.0, &git).unwrap().executable,
                expected,
                "{layout}"
            );
        }
    }

    #[test]
    fn bundled_ssh_keygen_rejects_programs_in_the_clone() {
        let repo = fixture::Repo::new();
        let root = repo.0.join("Git installation");
        verifier(&root);
        assert!(bundled_ssh_keygen(&repo.0, &root.join("cmd/git.exe")).is_none());
    }

    #[test]
    fn missing_bundled_ssh_keygen_allows_the_trusted_fallback() {
        let repo = fixture::Repo::new();
        let tools = fixture::Repo::empty();
        assert!(bundled_ssh_keygen(&repo.0, &tools.0.join("cmd/git.exe")).is_none());
        assert!(bundled_ssh_keygen(&repo.0, &tools.0.join("unknown/git.exe")).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn bundled_ssh_keygen_rejects_a_link_into_the_clone() {
        let repo = fixture::Repo::new();
        let tools = fixture::Repo::empty();
        let target = verifier(&repo.0);
        let bin = tools.0.join("usr/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(target, bin.join("ssh-keygen")).unwrap();
        assert!(bundled_ssh_keygen(&repo.0, &tools.0.join("cmd/git.exe")).is_none());
    }
}

#[cfg(test)]
mod sparse_setting_tests {
    use super::*;

    /// The checkout scan reads `core.sparseCheckout` as `git config --bool --get` reads it with
    /// the hardened reader, or names no answer, so that the caller asks git. Each row is the
    /// clone's config text for the key.
    #[test]
    fn the_checkout_scan_reads_sparse_checkout_like_git() {
        let rows: &[(&str, Option<bool>)] = &[
            ("", Some(false)),
            ("\tsparseCheckout = true\n", Some(true)),
            ("\tsparseCheckout = false\n", Some(false)),
            ("\tsparseCheckout = Yes\n", Some(true)),
            ("\tsparseCheckout = off\n", Some(false)),
            ("\tsparseCheckout = 0\n", Some(false)),
            ("\tsparseCheckout = 2\n", Some(true)),
            ("\tsparseCheckout =\n", Some(false)),
            ("\tsparseCheckout\n", Some(true)),
            (
                "\tsparseCheckout = true\n\tsparseCheckout = false\n",
                Some(false),
            ),
            ("\tsparseCheckout = 1k\n", None),
        ];
        for (text, expected) in rows {
            let repo = crate::git::fixtures::Repo::new();
            let config = repo.0.join(".git/config");
            let mut bytes = std::fs::read_to_string(&config).unwrap();
            bytes.push_str(&format!("[core]\n{text}"));
            std::fs::write(&config, bytes).unwrap();
            let (_, settings) = GitReader::open_with_settings(&repo.0).unwrap();
            assert_eq!(settings.sparse_checkout, *expected, "{text:?}");
            let mut command = crate::git_read_command(&repo.0).unwrap();
            command.args(["config", "--bool", "--get", "core.sparseCheckout"]);
            let git = crate::git_output(&mut command, &[]).unwrap();
            let git = git.status.success() && git.stdout == b"true\n";
            if let Some(expected) = expected {
                assert_eq!(*expected, git, "{text:?} as git reads it");
            }
        }
    }
}
