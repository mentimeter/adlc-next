//! A best-effort index of canonical shared git folders, not a second run store.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize, Serialize)]
struct List {
    #[serde(serialize_with = "super::lossy_paths")]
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
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|s| !s.is_empty())
            .map(|p| PathBuf::from(p).join("adlc/repos.json"))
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
            .map(|p| p.join("adlc/repos.json"))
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

pub fn add_at(path: &Path, common_dir: &Path) -> io::Result<()> {
    let common_dir = crate::git::plain_path(common_dir.canonicalize()?);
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
    lock_bounded(&lock)?;
    let mut repos = match read(path) {
        Ok(repos) => repos,
        Err(error) if error.kind() == io::ErrorKind::InvalidData => {
            fs::rename(path, suffixed(path, ".bad"))?;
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
    let result = (|| {
        let mut file = File::create(&tmp)?;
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

fn suffixed(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn lock_bounded(file: &File) -> io::Result<()> {
    for _ in 0..10 {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::Error(error)) => return Err(error),
            Err(std::fs::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::WouldBlock,
        "The repository list is busy. Start another run later to retry registration.",
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{ffi::OsString, os::unix::ffi::OsStringExt};

    #[test]
    fn repo_list_serializes_non_utf8_paths_lossily() {
        // Some Unix filesystems reject these bytes as a filename. The list's
        // serializer still has to accept a native path containing them.
        let path = PathBuf::from(OsString::from_vec(b"/synthetic/repo-\xff".to_vec()));
        let json = serde_json::to_string(&List {
            repos: vec![path.clone()],
        })
        .unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["repos"][0], path.to_string_lossy().as_ref());
        assert!(json.contains('\u{fffd}'));
    }
}
