//! A best-effort index of canonical shared git folders, not a second run store.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

/// A valid list holds only the `repos` key. A file with other keys is not a list, so a write
/// never drops them.
#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct List {
    repos: Vec<PathBuf>,
}

pub fn configured_path() -> Option<PathBuf> {
    std::path::absolute(environment_path()?)
        .ok()
        .map(crate::git::plain_path)
}

fn environment_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ADLC_NEXT_REPOS") {
        return (!path.is_empty()).then(|| PathBuf::from(path));
    }
    state_folder().map(|folder| folder.join("repos.json"))
}

/// The personal state folder of adlc-next, such as `~/.local/state/adlc`.
pub(crate) fn state_folder() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|s| !s.is_empty())
            .map(|p| PathBuf::from(p).join("adlc"))
    }
    #[cfg(not(windows))]
    {
        std::env::var_os("XDG_STATE_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .filter(|s| !s.is_empty())
                    .map(|p| PathBuf::from(p).join(".local/state"))
            })
            .map(|p| p.join("adlc"))
    }
}

pub fn read(path: &Path) -> io::Result<Vec<PathBuf>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let mut list: List = serde_json::from_slice(&bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    for path in &mut list.repos {
        *path = crate::git::plain_path(std::mem::take(path));
    }
    list.repos.sort();
    list.repos.dedup();
    Ok(list.repos)
}

/// Whether `ADLC_NEXT_REPOS` names the list. Such a path can name any file.
pub fn named_by_environment() -> bool {
    std::env::var_os("ADLC_NEXT_REPOS").is_some_and(|path| !path.is_empty())
}

/// Whether `path` is in a temporary folder, such as the folders of test and eval runs.
pub fn temporary(path: &Path) -> bool {
    let mut roots = vec![
        PathBuf::from("/tmp"),
        PathBuf::from("/private/tmp"),
        PathBuf::from("/var/folders"),
        PathBuf::from("/private/var/folders"),
        // scratch: allow: production code reads the system temporary folder to find temporary repositories.
        std::env::temp_dir(),
    ];
    // scratch: allow: production code reads the system temporary folder to find temporary repositories.
    if let Ok(real) = std::env::temp_dir().canonicalize() {
        roots.push(real);
    }
    roots.iter().any(|root| path.starts_with(root))
}

/// Whether `list` is the personal list in the state folder, such as
/// `~/.local/state/adlc/repos.json`.
pub fn personal(list: &Path) -> bool {
    state_folder()
        .and_then(|folder| std::path::absolute(folder.join("repos.json")).ok())
        .map(crate::git::plain_path)
        .is_some_and(|own| own == list)
}

/// Whether `list` keeps `common_dir`. The personal list leaves out repositories in temporary
/// folders: they belong to tests and evals, not to the owner's work. Any other list keeps every
/// repository.
pub fn kept(common_dir: &Path, list: &Path) -> bool {
    !temporary(common_dir) || !personal(list)
}

/// Adds `common_dir` to the list in the personal state folder. An invalid list is archived
/// next to it, then replaced.
pub fn add_at(path: &Path, common_dir: &Path) -> io::Result<()> {
    add(path, common_dir, true, true)
}

/// Adds `common_dir` to a list that `ADLC_NEXT_REPOS` names. The path can name any file, so
/// this never archives or replaces a file that is not a regular file with a valid list. It
/// does not wait for a held lock: a named list is optional and must not block a start.
pub fn add_named(path: &Path, common_dir: &Path) -> io::Result<()> {
    add(path, common_dir, false, false)
}

fn not_a_list(path: &Path, why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!(
            "ADLC_NEXT_REPOS names {}, which {why}. Point ADLC_NEXT_REPOS at a repository list, or unset it.",
            path.display()
        ),
    )
}

fn add(path: &Path, common_dir: &Path, repair: bool, wait: bool) -> io::Result<()> {
    if !repair {
        match fs::symlink_metadata(path) {
            Ok(meta) if !meta.file_type().is_file() => {
                return Err(not_a_list(path, "is not a regular file"));
            }
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    // Display JSON may replace invalid bytes, but the persistent index must
    // round-trip each path. Decline before creating any personal-state files.
    if common_dir.to_str().is_none() {
        return Ok(());
    }
    let common_dir = crate::git::plain_path(common_dir.canonicalize()?);
    // A Unicode symlink may resolve to a non-Unicode shared git folder.
    if common_dir.to_str().is_none() {
        return Ok(());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(suffixed(path, ".lock"))?;
    if wait {
        lock_bounded(&lock)?;
    } else {
        lock.try_lock().map_err(|error| match error {
            std::fs::TryLockError::Error(error) => error,
            std::fs::TryLockError::WouldBlock => io::Error::new(
                io::ErrorKind::WouldBlock,
                "The repository list is busy. Start another run later to retry registration.",
            ),
        })?;
    }
    let _lock = crate::file_lock::Held::new(lock);
    let mut repos = match read(path) {
        Ok(repos) => repos,
        Err(error) if error.kind() == io::ErrorKind::InvalidData && !repair => {
            return Err(not_a_list(path, "does not hold a repository list"));
        }
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            archive_invalid(path)?;
            vec![]
        }
        Err(error) => return Err(error),
    };
    if repos.contains(&common_dir) {
        return Ok(());
    }
    repos.push(common_dir);
    repos.sort();
    repos.dedup();
    let tmp = suffixed(path, ".tmp");
    // A named path's neighbour may be any file: never truncate or remove one that exists.
    let mut file = if repair {
        File::create(&tmp)?
    } else {
        OpenOptions::new().write(true).create_new(true).open(&tmp)?
    };
    let result = (|| {
        serde_json::to_writer(&mut file, &List { repos }).map_err(io::Error::other)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn archive_invalid(path: &Path) -> io::Result<()> {
    let millis = adlc_base::clock::now_ms();
    let mut number = 0_u64;
    loop {
        let backup = suffixed(path, &format!(".bad-{millis}-{number}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&backup)
        {
            Ok(reservation) => {
                // Replace only this newly reserved name, never an older archive.
                drop(reservation);
                let result = fs::rename(path, &backup);
                if result.is_err() {
                    let _ = fs::remove_file(&backup);
                }
                return result;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                number = number.checked_add(1).ok_or_else(|| io::Error::other(
                    "Cannot reserve an index archive name. Move old .bad-* files away, then retry registration."))?;
            }
            Err(error) => return Err(error),
        }
    }
}

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn lock_bounded(file: &File) -> io::Result<()> {
    lock_bounded_with_wait(file, std::thread::sleep)
}

fn lock_bounded_with_wait(
    file: &File,
    mut wait: impl FnMut(std::time::Duration),
) -> io::Result<()> {
    for attempt in 0..10 {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
            Err(std::fs::TryLockError::WouldBlock) if attempt < 9 => {
                wait(std::time::Duration::from_millis(50));
            }
            Err(std::fs::TryLockError::WouldBlock) => {}
        }
    }
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "The repository list is busy. Start another run later to retry registration.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    #[cfg(unix)]
    #[test]
    fn stored_repo_list_refuses_lossy_native_paths() {
        // Display JSON may be lossy, but a stored path must round-trip exactly.
        let path = PathBuf::from(OsString::from_vec(b"/synthetic/repo-\xff".to_vec()));
        assert!(serde_json::to_string(&List { repos: vec![path] }).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_registration_skips_all_index_writes() {
        let dir = crate::testutil::temp_dir("repos-native-path-skip");
        let list = dir.join("personal/repos.json");
        let invalid = [0xfe, 0xff].map(|byte| {
            let mut bytes = b"/synthetic/repo-".to_vec();
            bytes.push(byte);
            PathBuf::from(OsString::from_vec(bytes))
        });
        // No filesystem support for invalid filenames is needed: registration
        // must decline these inputs before canonicalization or index creation.
        for path in &invalid {
            add_at(&list, path).unwrap();
        }
        assert!(!list.parent().unwrap().exists());
        fs::create_dir(list.parent().unwrap()).unwrap();
        let original = b"{\"repos\":[\"/synthetic/kept\"]}\n";
        fs::write(&list, original).unwrap();
        for path in &invalid {
            add_at(&list, path).unwrap();
        }
        assert_eq!(fs::read(&list).unwrap(), original);
        assert!(!suffixed(&list, ".lock").exists());
    }

    #[test]
    fn the_personal_list_keeps_no_repository_in_a_temporary_folder() {
        let Some(own) = state_folder()
            .and_then(|folder| std::path::absolute(folder.join("repos.json")).ok())
            .map(crate::git::plain_path)
        else {
            return;
        };
        let other = PathBuf::from("/synthetic/other/repos.json");
        // scratch: allow: names a path under the system temporary folder; it makes no folder.
        let temp = std::env::temp_dir().join("synthetic-eval/.git");
        // (shared git folder, the personal list, kept)
        for (path, is_own, expected) in [
            (PathBuf::from("/synthetic/home/work/repo/.git"), true, true),
            (PathBuf::from("/tmp/synthetic-eval/.git"), true, false),
            (
                PathBuf::from("/private/var/folders/xy/T/synthetic-eval/.git"),
                true,
                false,
            ),
            (temp.clone(), true, false),
            (temp, false, true),
            (PathBuf::from("/tmp/synthetic-eval/.git"), false, true),
        ] {
            let list = if is_own { &own } else { &other };
            assert_eq!(super::kept(&path, list), expected, "{path:?} {list:?}");
        }
    }

    #[test]
    fn busy_lock_waits_only_between_attempts() {
        let dir = crate::testutil::temp_dir("repos-lock-retry-waits");
        let path = dir.join("repos.json.lock");
        let open = || {
            OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .open(&path)
                .unwrap()
        };
        let holder = open();
        holder.lock().unwrap();
        let contender = open();
        let mut waits = Vec::new();
        let error =
            lock_bounded_with_wait(&contender, |duration| waits.push(duration)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(waits, vec![std::time::Duration::from_millis(50); 9]);
    }
}
